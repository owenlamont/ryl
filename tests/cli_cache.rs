use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use common::cli::run;

/// A project beside, not inside, the user's cache folder: ryl keeps no cache otherwise.
struct Project {
    #[cfg_attr(
        not(unix),
        expect(dead_code, reason = "only Unix tests read it; it keeps the folder")
    )]
    home: TempDir,
    path: PathBuf,
}

impl Project {
    fn path(&self) -> &Path {
        &self.path
    }
}

fn project() -> Project {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().canonicalize().unwrap().join("project");
    fs::create_dir(&path).unwrap();
    Project { home, path }
}

fn ryl(project: &Path) -> Command {
    common::cli::ryl(project.parent().unwrap())
}

fn entries(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root.join(env!("CARGO_PKG_VERSION")))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[test]
fn check_reuses_diagnostics_and_invalidates_content_and_config() {
    let dir = project();
    let config = dir.path().join("ryl.toml");
    let file = dir.path().join("a.yaml");
    fs::write(
        &config,
        "[lint.rules]\nnew-line-at-end-of-file = 'enable'\n",
    )
    .unwrap();
    fs::write(&file, "a: b").unwrap();
    let run_check = || {
        run(ryl(dir.path())
            .current_dir(dir.path())
            .args(["check", "-c"])
            .arg(&config)
            .arg(&file))
    };
    let first = run_check();
    assert_eq!(first.0, 1);
    assert_eq!(run_check(), first);
    let root = dir.path().join(".ryl_cache");
    assert_eq!(entries(&root).len(), 1);
    assert_eq!(fs::read_to_string(root.join(".gitignore")).unwrap(), "*\n");
    assert!(root.join("CACHEDIR.TAG").exists());

    let uncached = run(ryl(dir.path())
        .args(["check", "--no-cache", "-c"])
        .arg(&config)
        .arg(&file));
    assert_eq!(uncached, first);
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, "a: c").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(run_check(), first);
    assert_eq!(entries(&root).len(), 2);
    fs::write(&config, "[lint.rules]\ntrailing-spaces = 'enable'\n").unwrap();
    assert_eq!(run_check().0, 0);
    assert_eq!(entries(&root).len(), 3);
}

#[test]
fn encoding_override_removal_invalidates_cached_lint_result() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, b"name: caf\xe9\n").unwrap();
    let check = |encoding: Option<&str>| {
        let mut cmd = ryl(dir.path());
        cmd.current_dir(dir.path())
            .args(["check", "--enable", "new-line-at-end-of-file"])
            .arg(&file);
        match encoding {
            Some(label) => cmd.env("YAMLLINT_FILE_ENCODING", label),
            None => cmd.env_remove("YAMLLINT_FILE_ENCODING"),
        };
        run(&mut cmd)
    };
    let (code, _, stderr) = check(Some("latin-1"));
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("YAMLLINT_FILE_ENCODING"), "{stderr}");
    assert_eq!(entries(&dir.path().join(".ryl_cache")).len(), 1);

    let (code, _, stderr) = check(None);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("invalid utf-8 data"), "{stderr}");
}

#[test]
fn cached_lint_repeats_encoding_override_warning() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "name: value\n").unwrap();
    let check = || {
        run(ryl(dir.path())
            .current_dir(dir.path())
            .env("YAMLLINT_FILE_ENCODING", "utf-8")
            .args(["check", "--enable", "new-line-at-end-of-file"])
            .arg(&file))
    };
    let first = check();
    assert_eq!(first.0, 0, "{}", first.2);
    assert!(first.2.contains("YAMLLINT_FILE_ENCODING"), "{}", first.2);
    assert_eq!(check(), first);
    assert_eq!(entries(&dir.path().join(".ryl_cache")).len(), 1);
}

#[test]
fn cached_format_repeats_encoding_override_warning() {
    let dir = project();
    fs::write(dir.path().join(".ryl.toml"), "[format]\n").unwrap();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "name: value\n").unwrap();
    let format = || {
        run(ryl(dir.path())
            .current_dir(dir.path())
            .env("YAMLLINT_FILE_ENCODING", "utf-8")
            .arg("format")
            .arg(&file))
    };
    let first = format();
    assert_eq!(first.0, 0, "{}", first.2);
    assert!(first.2.contains("YAMLLINT_FILE_ENCODING"), "{}", first.2);
    assert_eq!(format(), first);
    assert_eq!(entries(&dir.path().join(".ryl_cache")).len(), 1);
}

#[test]
fn cached_file_before_read_error_keeps_notices_in_every_mode() {
    let dir = project();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    let clean = dir.path().join("clean.yaml");
    let bad = dir.path().join("bad.yaml");
    fs::write(&clean, "name: value\n").unwrap();
    fs::write(&bad, b"name: \xff\n").unwrap();

    for mode in [
        &["format"][..],
        &["format", "--check"],
        &["format", "--diff"],
        &["check", "--fix"],
        &["check", "--diff"],
    ] {
        let run_mode = |no_cache: bool, include_bad: bool| {
            let mut cmd = ryl(dir.path());
            cmd.current_dir(dir.path())
                .env("YAMLLINT_FILE_ENCODING", "utf-8")
                .args(mode);
            if no_cache {
                cmd.arg("--no-cache");
            }
            cmd.arg(&clean);
            if include_bad {
                cmd.arg(&bad);
            }
            run(&mut cmd)
        };
        assert_eq!(run_mode(false, false).0, 0, "{mode:?}");
        let uncached = run_mode(true, true);
        let cached = run_mode(false, true);
        assert_eq!(cached.0, uncached.0, "{mode:?}");
        assert_eq!(cached.2, uncached.2, "{mode:?}");
        assert!(
            cached.2.contains("invalid utf-8 data"),
            "{mode:?}: {}",
            cached.2
        );
    }
}

#[test]
fn github_actions_renders_cached_problems_each_run() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "name: value").unwrap();
    let check = |github: bool| {
        let mut cmd = ryl(dir.path());
        cmd.current_dir(dir.path())
            .args(["check", "--enable", "new-line-at-end-of-file"])
            .arg(&file);
        if github {
            cmd.env("GITHUB_ACTIONS", "true")
                .env("GITHUB_WORKFLOW", "test");
        } else {
            cmd.env_remove("GITHUB_ACTIONS")
                .env_remove("GITHUB_WORKFLOW");
        }
        run(&mut cmd)
    };
    let standard = check(false);
    assert_eq!(standard.0, 1, "{}", standard.2);
    let github = check(true);
    assert_eq!(github.0, 1, "{}", github.2);
    assert!(github.2.contains("::error file="), "{}", github.2);
    assert!(github.2.contains("new-line-at-end-of-file"), "{}", github.2);
    assert_eq!(entries(&dir.path().join(".ryl_cache")).len(), 1);
}

#[test]
fn corrupt_entry_is_rebuilt_and_version_directory_isolated() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let root = dir.path().join(".ryl_cache");
    let command = || {
        run(ryl(dir.path())
            .current_dir(dir.path())
            .args(["check", "--enable", "ALL", "--cache-dir"])
            .arg(&root)
            .arg(&file))
    };
    let first = command();
    let entry = entries(&root).pop().unwrap();
    fs::write(&entry, b"broken").unwrap();
    assert_eq!(command(), first);
    assert_ne!(fs::read(&entry).unwrap(), b"broken");
    fs::create_dir(root.join("other-version")).unwrap();
    fs::write(
        root.join("other-version").join(entry.file_name().unwrap()),
        b"broken JSON",
    )
    .unwrap();
    assert_eq!(command(), first);
}

#[test]
fn controls_stdin_and_unusable_directory() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let cache = dir.path().join("custom");
    let (code, _, _) = run(ryl(dir.path())
        .args(["check", "--enable", "ALL", "--cache-dir"])
        .arg(&cache)
        .arg(&file));
    assert_ne!(code, 2);
    assert_eq!(entries(&cache).len(), 1);
    let bypass = dir.path().join("bypass");
    let _ = run(ryl(dir.path())
        .env("RYL_NO_CACHE", "1")
        .args(["check", "--enable", "ALL", "--cache-dir"])
        .arg(&bypass)
        .arg(&file));
    assert!(!bypass.exists());
    let disabled = dir.path().join("disabled");
    let _ = run(ryl(dir.path())
        .args(["check", "--enable", "ALL", "--no-cache", "--cache-dir"])
        .arg(&disabled)
        .arg(&file));
    assert!(!disabled.exists());
    let stdin_cache = dir.path().join("stdin-cache");
    let stdin = common::cli::stdin_output(
        ryl(dir.path())
            .env("RYL_CACHE_DIR", &stdin_cache)
            .args(["check", "--enable", "ALL", "--stdin-filename"])
            .arg(&file)
            .arg("-"),
        b"a: b\n",
        Result::unwrap,
    );
    assert_ne!(stdin.status.code(), Some(2));
    assert!(!stdin_cache.exists());
    let blocked = dir.path().join("blocked");
    fs::write(&blocked, "file").unwrap();
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["check", "--enable", "ALL", "--cache-dir"])
        .arg(&blocked)
        .arg(&file));
    assert_eq!(code, 2);
    assert!(stderr.contains("cache"));
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["format", "--cache-dir"])
        .arg(&blocked)
        .arg(&file));
    assert_eq!(code, 2, "{stderr}");
}

#[test]
fn malformed_entry_destination_reports_cache_error() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let root = dir.path().join("cache");
    let check = || {
        run(ryl(dir.path())
            .args(["check", "--enable", "ALL", "--cache-dir"])
            .arg(&root)
            .arg(&file))
    };
    let _ = check();
    let entry = entries(&root).pop().unwrap();
    fs::remove_file(&entry).unwrap();
    fs::create_dir(&entry).unwrap();
    assert_eq!(check().0, 2);

    let format_root = dir.path().join("format-cache");
    let format = |check: bool| {
        let mut cmd = ryl(dir.path());
        cmd.args(["format", "--cache-dir"]).arg(&format_root);
        if check {
            cmd.arg("--check");
        }
        run(cmd.arg(&file))
    };
    assert_eq!(format(true).0, 0);
    assert_eq!(
        format(true),
        (0, String::new(), "1 file already formatted\n".to_string()),
        "a cache hit counts as already formatted"
    );
    let entry = entries(&format_root).pop().unwrap();
    fs::remove_file(&entry).unwrap();
    fs::create_dir(&entry).unwrap();
    assert_eq!(format(true).0, 2);
    assert_eq!(format(false).0, 2);
}

#[cfg(unix)]
#[test]
fn unwritable_cache_directory_exits_two() {
    use std::os::unix::fs::PermissionsExt;

    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let root = dir.path().join("cache");
    let version = root.join(env!("CARGO_PKG_VERSION"));
    fs::create_dir_all(&version).unwrap();
    fs::set_permissions(&version, fs::Permissions::from_mode(0o555)).unwrap();
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["check", "--enable", "ALL", "--cache-dir"])
        .arg(&root)
        .arg(&file));
    fs::set_permissions(&version, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("cache"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn unwritable_cache_support_files_exit_two() {
    use std::os::unix::fs::PermissionsExt;

    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    for existing_gitignore in [false, true] {
        let root = dir.path().join(format!("cache-{existing_gitignore}"));
        fs::create_dir_all(root.join(env!("CARGO_PKG_VERSION"))).unwrap();
        if existing_gitignore {
            fs::write(root.join(".gitignore"), "*\n").unwrap();
        }
        fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();
        let (code, _, stderr) = run(ryl(dir.path())
            .args(["check", "--enable", "ALL", "--cache-dir"])
            .arg(&root)
            .arg(&file));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(code, 2, "{stderr}");
        assert!(stderr.contains("cache"), "{stderr}");
    }
}

#[test]
fn cache_directory_precedence_and_diff_bypass() {
    let dir = project();
    let config = dir.path().join("ryl.toml");
    let file = dir.path().join("a.yaml");
    fs::write(
        &config,
        "cache-dir = 'configured'\n[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    fs::write(&file, "a: b\n").unwrap();
    let configured = dir.path().join("configured");
    let environment = dir.path().join("environment");
    let cli = dir.path().join("cli");
    assert_eq!(
        run(ryl(dir.path())
            .args(["check", "-c"])
            .arg(&config)
            .arg(&file))
        .0,
        0
    );
    assert_eq!(entries(&configured).len(), 1);
    assert_eq!(
        run(ryl(dir.path())
            .env("RYL_CACHE_DIR", &environment)
            .args(["check", "-c"])
            .arg(&config)
            .arg(&file))
        .0,
        0
    );
    assert_eq!(entries(&environment).len(), 1);
    assert_eq!(
        run(ryl(dir.path())
            .env("RYL_CACHE_DIR", &environment)
            .args(["check", "--cache-dir"])
            .arg(&cli)
            .arg("-c")
            .arg(&config)
            .arg(&file))
        .0,
        0
    );
    assert_eq!(entries(&cli).len(), 1);
    let diff = dir.path().join("diff");
    assert_eq!(
        run(ryl(dir.path())
            .args(["format", "--diff", "--cache-dir"])
            .arg(&diff)
            .arg(&file))
        .0,
        0
    );
    assert!(!diff.exists());
}

#[test]
fn relative_cache_paths_use_their_source_directory() {
    let dir = project();
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    let config = project.join("ryl.toml");
    let file = project.join("a.yaml");
    fs::write(
        &config,
        "cache-dir = 'configured'\n[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    fs::write(&file, "a: b\n").unwrap();
    let check = |args: &[&str], environment: Option<&str>| {
        let mut cmd = ryl(dir.path());
        cmd.current_dir(dir.path())
            .args(["check", "-c"])
            .arg(&config);
        if let Some(directory) = environment {
            cmd.env("RYL_CACHE_DIR", directory);
        }
        run(cmd.args(args).arg(&file)).0
    };
    assert_eq!(check(&[], None), 0);
    assert_eq!(entries(&project.join("configured")).len(), 1);
    assert_eq!(check(&[], Some("environment")), 0);
    assert_eq!(entries(&dir.path().join("environment")).len(), 1);
    assert!(!project.join("environment").exists());
    assert_eq!(check(&["--cache-dir", "cli"], Some("environment")), 0);
    assert_eq!(entries(&dir.path().join("cli")).len(), 1);
    assert!(!project.join("cli").exists());
}

#[test]
fn default_cache_uses_cwd_with_explicit_config_elsewhere() {
    let dir = project();
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    let config = project.join("ryl.toml");
    let file = project.join("a.yaml");
    fs::write(&config, "[lint.rules]\ntrailing-spaces = 'enable'\n").unwrap();
    fs::write(&file, "a: b\n").unwrap();
    let (code, _, stderr) = run(ryl(dir.path())
        .current_dir(dir.path())
        .args(["check", "-c"])
        .arg(&config)
        .arg(&file));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(entries(&dir.path().join(".ryl_cache")).len(), 1);
    assert!(!project.join(".ryl_cache").exists());
}

#[test]
fn markdown_cache_matches_disabled_output() {
    let dir = project();
    let file = dir.path().join("doc.md");
    fs::write(&file, "```yaml\na: b \n```\n").unwrap();
    let check = |no_cache: bool| {
        let mut cmd = ryl(dir.path());
        cmd.current_dir(dir.path()).args([
            "check",
            "--markdown",
            "--enable",
            "trailing-spaces",
        ]);
        if no_cache {
            cmd.arg("--no-cache");
        }
        run(cmd.arg(&file))
    };
    let cold = check(false);
    assert_eq!(cold.0, 1);
    assert_eq!(check(false), cold);
    assert_eq!(check(true), cold);
}

#[cfg(unix)]
#[test]
fn symlinked_cache_root_and_version_are_refused() {
    use std::os::unix::fs::symlink;

    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    let default_root = dir.path().join(".ryl_cache");
    symlink(&target, &default_root).unwrap();
    let run_check = |cache_dir: Option<&Path>| {
        let mut cmd = ryl(dir.path());
        cmd.current_dir(dir.path())
            .args(["check", "--enable", "ALL"]);
        if let Some(cache_dir) = cache_dir {
            cmd.arg("--cache-dir").arg(cache_dir);
        }
        run(cmd.arg(&file))
    };
    let (code, _, stderr) = run_check(None);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("symlinked directory"), "{stderr}");
    let (code, _, stderr) = run_check(Some(&default_root));
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("symlinked directory"), "{stderr}");
    for suffix in ["/", "/.", "/nested"] {
        let spelling = format!("{}{suffix}", default_root.display());
        let (code, _, stderr) = run_check(Some(Path::new(&spelling)));
        assert_eq!(code, 2, "{spelling}: {stderr}");
        assert!(stderr.contains("symlinked directory"), "{stderr}");
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }
    fs::remove_file(&default_root).unwrap();
    fs::create_dir(&default_root).unwrap();
    symlink(&target, default_root.join(env!("CARGO_PKG_VERSION"))).unwrap();
    let (code, _, stderr) = run_check(None);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("symlinked directory"), "{stderr}");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn symlinked_cache_root_spellings_are_refused_from_env_and_toml() {
    use std::os::unix::fs::symlink;

    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = dir.path().join("link");
    symlink(&target, &link).unwrap();
    let config = dir.path().join("ryl.toml");
    for suffix in ["", "/", "/."] {
        let spelling = format!("{}{suffix}", link.display());
        for source in ["env", "toml"] {
            let mut cmd = ryl(dir.path());
            cmd.current_dir(dir.path()).arg("check");
            if source == "env" {
                cmd.env("RYL_CACHE_DIR", &spelling)
                    .args(["--enable", "ALL"]);
            } else {
                fs::write(
                    &config,
                    format!("cache-dir = '{spelling}'\n[lint.rules]\ntrailing-spaces = 'enable'\n"),
                )
                .unwrap();
                cmd.arg("-c").arg(&config);
            }
            let (code, _, stderr) = run(cmd.arg(&file));
            assert_eq!(code, 2, "{source} {spelling}: {stderr}");
            let reason = if source == "env" {
                "symlinked directory"
            } else {
                "no symlink"
            };
            assert!(stderr.contains(reason), "{stderr}");
            assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        }
    }
}

#[cfg(windows)]
#[test]
fn junction_cache_root_spellings_are_refused() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    let junction = dir.path().join("junction");
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for suffix in ["", "\\", "\\."] {
        let spelling = format!("{}{suffix}", junction.display());
        let (code, _, stderr) = run(ryl(dir.path())
            .args(["check", "--enable", "ALL", "--cache-dir", &spelling])
            .arg(&file));
        assert_eq!(code, 2, "{spelling}: {stderr}");
        assert!(stderr.contains("symlinked directory"), "{stderr}");
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }
}

#[test]
fn directory_run_reuses_every_entry() {
    let dir = project();
    fs::write(
        dir.path().join(".ryl.toml"),
        "exclude = ['skip/']\n[lint]\nper-file-ignores = { 'b*.yaml' = ['trailing-spaces'] }\n\
         [lint.rules]\ntrailing-spaces = 'enable'\n\
         [[lint.per-line-ignores]]\nregex = '^x'\npath = 'b*.yaml'\nrules = ['ALL']\n",
    )
    .unwrap();
    for index in 0..300 {
        fs::write(dir.path().join(format!("{index}.yaml")), "a: b \n").unwrap();
    }
    let check = || {
        run(ryl(dir.path())
            .current_dir(dir.path())
            .arg("check")
            .arg(dir.path()))
    };
    let first = check();
    let root = dir.path().join(".ryl_cache");
    assert_eq!(entries(&root).len(), 2);
    assert_eq!(check(), first);
    assert_eq!(entries(&root).len(), 2);
}

#[test]
fn existing_support_files_are_never_rewritten() {
    let dir = project();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let root = dir.path().join("cache");
    fs::create_dir(&root).unwrap();
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("victim"), root.join("CACHEDIR.TAG"))
        .unwrap();
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["check", "--enable", "ALL", "--cache-dir"])
        .arg(&root)
        .arg(&file));
    assert_ne!(code, 2, "{stderr}");
    assert_eq!(
        fs::read_to_string(root.join(".gitignore")).unwrap(),
        "target/\n"
    );
    assert!(!dir.path().join("victim").exists());
}

#[test]
fn format_marks_clean_files_and_invalidates_changed_content() {
    let dir = project();
    fs::write(dir.path().join(".ryl.toml"), "[format]\n").unwrap();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let command = || {
        run(ryl(dir.path())
            .current_dir(dir.path())
            .arg("format")
            .arg(&file))
    };
    assert_eq!(command().0, 0);
    let root = dir.path().join(".ryl_cache");
    assert_eq!(entries(&root).len(), 1);
    assert_eq!(command().0, 0);
    assert_eq!(entries(&root).len(), 1);
    fs::write(&file, "a: c\n").unwrap();
    assert_eq!(command().0, 0);
    assert_eq!(entries(&root).len(), 2);
}

#[cfg(unix)]
#[test]
fn format_cache_preserves_unrepresentable_filename_notice() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let dir = project();
    fs::write(dir.path().join(".ryl.toml"), "[format]\n").unwrap();
    for name in [
        OsString::from("bad\nname.yaml"),
        OsString::from_vec(b"bad\xffname.yaml".to_vec()),
    ] {
        let file = dir.path().join(name);
        fs::write(&file, "a: b\n").unwrap();
        assert_eq!(
            run(ryl(dir.path())
                .current_dir(dir.path())
                .arg("format")
                .arg(&file))
            .0,
            0
        );
        let (code, _, stderr) = run(ryl(dir.path())
            .current_dir(dir.path())
            .args(["format", "--check"])
            .arg(&file));
        assert_eq!(code, 0, "{stderr}");
        assert!(stderr.contains("skipped by --check"), "{stderr}");
    }
    assert!(entries(&dir.path().join(".ryl_cache")).is_empty());
}

#[test]
fn parallel_cached_lint_propagates_cache_setup_error() {
    let dir = project();
    let first = dir.path().join("first.yaml");
    let second = dir.path().join("second.yaml");
    let cache = dir.path().join("cache-file");
    fs::write(&first, "a: b\n").unwrap();
    fs::write(&second, "c: d\n").unwrap();
    fs::write(&cache, "not a directory").unwrap();
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["check", "--enable", "ALL", "--cache-dir"])
        .arg(&cache)
        .arg(&first)
        .arg(&second));
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("cache"), "{stderr}");
}

#[cfg(unix)]
mod key {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn check(dir: &Path, cache_home: &Path) -> i32 {
        run(ryl(dir)
            .current_dir(dir)
            .env("XDG_CACHE_HOME", cache_home)
            .env("HOME", cache_home)
            .args(["check", "--enable", "trailing-spaces", "."]))
        .0
    }

    fn stored_key(home: &Path) -> Option<PathBuf> {
        ["ryl", ".cache/ryl", "Library/Caches/ryl"]
            .map(|dir| home.join(dir).join("result-cache-key"))
            .into_iter()
            .find(|path| path.exists())
    }

    fn project_with_file() -> Project {
        let dir = project();
        fs::write(dir.path().join("a.yaml"), "a: b\n").unwrap();
        dir
    }

    /// Replace the stored batches with `bytes`, named as `home`'s user would name them.
    fn store_batch(root: &Path, home: &Path, bytes: &[u8]) {
        for batch in entries(root) {
            fs::remove_file(batch).unwrap();
        }
        let key = fs::read(stored_key(home).unwrap()).unwrap();
        let mut hash = blake3::Hasher::new_keyed(&key.try_into().unwrap());
        hash.update(b"batch\0").update(bytes);
        let name = format!("lint-{}.postcard", hash.finalize().to_hex());
        fs::write(root.join(env!("CARGO_PKG_VERSION")).join(name), bytes).unwrap();
    }

    #[test]
    fn decides_which_batches_are_served() {
        let dir = project_with_file();
        let (home, root) = (dir.home.path(), dir.path().join(".ryl_cache"));
        let other = tempfile::tempdir().unwrap();
        assert_eq!(check(dir.path(), other.path()), 0);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(check(dir.path(), home), 0);
        // Postcard layout of a one-entry batch: map length, then the 64-byte hex name,
        // then one problem as (line, column, level, message, rule, hidden unsafe fix).
        let name = fs::read(&entries(&root)[0]).unwrap()[2..66].to_vec();
        let batch = |level: u8, rule: &[u8]| {
            [&[1, 64][..], &name, &[1, 1, 1, level, 1, b'x'], rule, &[0]].concat()
        };
        for (signer, bytes, expected) in [
            (home, batch(0, &[0]), 1),
            (other.path(), batch(0, &[0]), 0),
            (home, batch(2, &[0]), 0),
            (home, batch(0, b"\x01\x07unknown"), 0),
            (home, b"broken".to_vec(), 0),
        ] {
            store_batch(&root, signer, &bytes);
            assert_eq!(check(dir.path(), home), expected, "{bytes:?}");
        }
    }

    #[test]
    fn is_checked_before_a_batch_is_decoded() {
        let dir = project_with_file();
        let version = dir
            .path()
            .join(".ryl_cache")
            .join(env!("CARGO_PKG_VERSION"));
        fs::create_dir_all(&version).unwrap();
        // One entry holding 5 million problems, each larger decoded than its six bytes.
        let count = [0xc0, 0x96, 0xb1, 0x02];
        let problems = [1, 1, 0, 0, 0, 0].repeat(5_000_000);
        let bytes = [&[1, 64][..], &[b'0'; 64], &count, &problems].concat();
        fs::write(version.join("lint-0"), bytes).unwrap();
        let (code, _, stderr) = run(Command::new("sh")
            .args([
                "-c",
                "ulimit -v 300000 && exec \"$0\" check --enable anchors .",
            ])
            .arg(env!("CARGO_BIN_EXE_ryl"))
            .env("HOME", dir.home.path())
            .env("RAYON_NUM_THREADS", "1")
            .env_remove("XDG_CACHE_HOME")
            .current_dir(dir.path()));
        assert_eq!(code, 0, "{stderr}");
    }

    #[test]
    fn is_private_to_the_user_and_kept_between_runs() {
        let dir = project_with_file();
        let home = dir.home.path();
        assert_eq!(check(dir.path(), home), 0);
        let path = stored_key(home).unwrap();
        let key = fs::read(&path).unwrap();
        assert_eq!(key.len(), 32);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(check(dir.path(), &dir.path().join("..")), 0);
        assert_eq!(fs::read(&path).unwrap(), key);
        assert_eq!(entries(&dir.path().join(".ryl_cache")).len(), 1);
    }

    #[test]
    fn parallel_first_runs_agree() {
        let dir = project_with_file();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| assert_eq!(check(dir.path(), dir.home.path()), 0));
            }
        });
        let root = dir.path().join(".ryl_cache");
        let names = entries(&root)
            .iter()
            .map(|batch| fs::read(batch).unwrap())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(names.len(), 1, "every run named the entry alike");
    }

    #[test]
    fn inside_the_project_or_a_checkout_disables_the_cache() {
        let dir = project_with_file();
        let inside = dir.path().join("cache-home");
        let linked = dir.home.path().join("linked");
        let checkout = dir.home.path().join("checkout");
        fs::create_dir(&inside).unwrap();
        symlink(&inside, &linked).unwrap();
        fs::create_dir_all(checkout.join(".git")).unwrap();
        for cache_home in [&inside, &linked, &checkout] {
            assert_eq!(check(dir.path(), cache_home), 0);
            assert_eq!(stored_key(cache_home), None, "{cache_home:?}");
            assert!(!dir.path().join(".ryl_cache").exists());
        }
    }

    #[test]
    fn others_can_read_or_that_is_a_link_disables_the_cache() {
        let dir = project_with_file();
        let home = dir.home.path();
        assert_eq!(check(dir.path(), home), 0);
        let cache = dir.path().join(".ryl_cache");
        let path = stored_key(home).unwrap();
        let moved = home.join("moved-key");
        for change in ["group", "others", "link"] {
            let mode = match change {
                "group" => 0o640,
                "others" => 0o604,
                _ => 0o600,
            };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            if change == "link" {
                fs::rename(&path, &moved).unwrap();
                symlink(&moved, &path).unwrap();
            }
            fs::remove_dir_all(&cache).unwrap();
            assert_eq!(check(dir.path(), home), 0);
            assert!(!cache.exists(), "{change}");
            fs::create_dir(&cache).unwrap();
        }
    }

    #[test]
    fn that_cannot_be_stored_or_read_disables_the_cache() {
        let dir = project_with_file();
        let blocked = dir.home.path().join("blocked");
        fs::write(&blocked, "a file").unwrap();
        let damaged = dir.home.path().join("damaged");
        for folder in ["ryl", "Library/Caches/ryl"] {
            fs::create_dir_all(damaged.join(folder)).unwrap();
            fs::write(damaged.join(folder).join("result-cache-key"), "short").unwrap();
        }
        for cache_home in [&blocked, &damaged] {
            assert_eq!(check(dir.path(), cache_home), 0);
            assert!(!dir.path().join(".ryl_cache").exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn a_linked_probe_name_leaves_its_target_alone() {
    let dir = project();
    let victim = dir.home.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    fs::write(dir.path().join("a.yaml"), "a: b\n").unwrap();
    let version = dir
        .path()
        .join(".ryl_cache")
        .join(env!("CARGO_PKG_VERSION"));
    fs::create_dir_all(&version).unwrap();
    // `exec` gives ryl the shell's own process id, which names the probe.
    let script =
        "ln -s \"$1\" \"$2/.probe-$$\" && exec \"$0\" check --enable trailing-spaces .";
    let (code, _, stderr) = run(Command::new("sh")
        .args(["-c", script, env!("CARGO_BIN_EXE_ryl")])
        .args([&victim, &version])
        .env("HOME", dir.home.path())
        .env_remove("XDG_CACHE_HOME")
        .current_dir(dir.path()));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}
