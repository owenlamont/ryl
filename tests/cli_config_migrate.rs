use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::run;

#[test]
fn migrate_configs_resolves_yaml11_scalars_before_writing_toml() {
    let td = tempdir().unwrap();
    fs::write(
        td.path().join("base.yaml"),
        "rules:\n  truthy:\n    check-keys: no\n",
    )
    .unwrap();
    fs::write(
        td.path().join(".yamllint"),
        "\
extends: base.yaml
rules:
  line-length:
    max: 017
    allow-non-breakable-words: YES
  indentation:
    spaces: 1_0
  colons:
    max-spaces-after: 1:20
  comments:
    min-spaces-from-content: 0b11
  braces:
    max-spaces-inside: 0o17
  quoted-strings:
    required: false
    extra-required: [1e3]
",
    )
    .unwrap();
    let (code, out, err) = run(common::cli::ryl(td.path())
        .args(["--migrate-configs", "--migrate-write", "--migrate-root"])
        .arg(td.path()));
    assert_eq!(code, 0, "{out}\n{err}");
    let text = fs::read_to_string(td.path().join(".ryl.toml")).unwrap();
    let config: toml::Value = toml::from_str(&text).unwrap();
    let rules = &config["lint"]["rules"];
    assert_eq!(rules["truthy"]["check-keys"].as_bool(), Some(false));
    assert_eq!(
        rules["line-length"]["allow-non-breakable-words"].as_bool(),
        Some(true)
    );
    assert_eq!(
        rules["quoted-strings"]["extra-required"][0].as_str(),
        Some("1e3")
    );
    for (rule, option, expected) in [
        ("line-length", "max", 15),
        ("indentation", "spaces", 10),
        ("colons", "max-spaces-after", 80),
        ("comments", "min-spaces-from-content", 3),
        ("braces", "max-spaces-inside", 15),
    ] {
        assert_eq!(rules[rule][option].as_integer(), Some(expected), "{text}");
    }
}

#[test]
fn migrating_multiple_targets_to_stdout_labels_separate_configurations() {
    let dir = tempdir().unwrap();
    for name in ["first", "second"] {
        let project = dir.path().join(name);
        fs::create_dir(&project).unwrap();
        fs::write(project.join(".yamllint"), "rules: {truthy: enable}\n").unwrap();
    }
    let (code, stdout, stderr) = run(common::cli::ryl(dir.path())
        .args(["--migrate-configs", "--migrate-stdout", "--migrate-root"])
        .arg(dir.path()));
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains(
        "# Multiple targets follow; each section is a separate configuration."
    ));
    assert_eq!(stdout.matches("[lint.rules]").count(), 2, "{stdout}");
}

#[test]
fn migrate_configs_dry_run_does_not_write_files() {
    let td = tempdir().unwrap();
    let root = td.path();
    fs::write(
        root.join(".yamllint"),
        "rules: { document-start: disable }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(root));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains(".yamllint ->"));
    assert!(
        stdout.contains(
            "`--migrate-stdout` to see the migrated content, or `--migrate-write`"
        ),
        "{stdout}"
    );
    assert!(!root.join(".ryl.toml").exists());
}

#[test]
fn migrate_configs_write_with_rename_flattens_extends() {
    let td = tempdir().unwrap();
    let root = td.path();
    fs::write(
        root.join("base.yaml"),
        "rules: { truthy: { level: error } }\n",
    )
    .unwrap();
    fs::write(
        root.join(".yamllint"),
        "extends: base.yaml\nrules: { document-start: disable }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(root)
        .arg("--migrate-write")
        .arg("--migrate-rename-old")
        .arg(".bak"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");

    let toml = fs::read_to_string(root.join(".ryl.toml")).unwrap();
    assert!(toml.contains("document-start = \"disable\""));
    assert!(toml.contains("[lint.rules.truthy]"));
    assert!(toml.contains("level = \"error\""));
    assert!(!root.join(".yamllint").exists());
    assert!(root.join(".yamllint.bak").exists());
}

#[test]
fn migrating_an_enabled_rule_keeps_the_level_and_options_of_its_base() {
    let td = tempdir().unwrap();
    fs::write(
        td.path().join(".yamllint"),
        "extends: relaxed\nrules: { line-length: enable }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .args(["--migrate-configs", "--migrate-stdout", "--migrate-root"])
        .arg(td.path()));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    let expected = "[lint.rules.line-length]\n\
                    allow-non-breakable-inline-mappings = true\n\
                    level = \"warning\"\n";
    assert!(stdout.contains(expected), "{stdout}");
}

#[test]
fn migrate_configs_warns_when_multiple_yaml_configs_share_directory() {
    let td = tempdir().unwrap();
    let root = td.path();
    fs::write(root.join(".yamllint"), "rules: {}\n").unwrap();
    fs::write(
        root.join(".yamllint.yml"),
        "rules: { document-start: disable }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(root));
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(stderr.contains("warning: skipping lower-precedence config"));
}

#[test]
fn migrate_configs_write_with_delete_old_removes_skipped_lower_precedence_files() {
    let td = tempdir().unwrap();
    let root = td.path();
    let primary = root.join(".yamllint");
    let skipped = root.join(".yamllint.yml");
    fs::write(&primary, "rules: {}\n").unwrap();
    fs::write(&skipped, "rules: { document-start: disable }\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(root)
        .arg("--migrate-write")
        .arg("--migrate-delete-old"));
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(!primary.exists());
    assert!(!skipped.exists());
}

#[test]
fn migrate_configs_write_with_rename_old_renames_skipped_lower_precedence_files() {
    let td = tempdir().unwrap();
    let root = td.path();
    let primary = root.join(".yamllint");
    let skipped = root.join(".yamllint.yml");
    fs::write(&primary, "rules: {}\n").unwrap();
    fs::write(&skipped, "rules: { document-start: disable }\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(root)
        .arg("--migrate-write")
        .arg("--migrate-rename-old")
        .arg(".bak"));
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(!primary.exists());
    assert!(!skipped.exists());
    assert!(root.join(".yamllint.bak").exists());
    assert!(root.join(".yamllint.yml.bak").exists());
}

#[test]
fn migrate_rename_and_delete_conflict() {
    let td = tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(td.path())
        .arg("--migrate-write")
        .arg("--migrate-rename-old")
        .arg(".bak")
        .arg("--migrate-delete-old"));
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(stderr.contains("cannot be used with"));
}

#[test]
fn migrate_delete_old_requires_write() {
    let td = tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(td.path())
        .arg("--migrate-delete-old"));
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(stderr.contains("required"));
}

#[test]
fn migrate_options_require_migrate_configs() {
    let td = tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-root")
        .arg(td.path())
        .arg(td.path()));
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(stderr.contains("--migrate-configs"));
}

#[test]
fn migrate_configs_empty_default_root_prints_no_configs_message() {
    let td = tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .current_dir(td.path())
        .arg("--migrate-configs"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("No legacy config files migrated under"));
    assert!(!stdout.contains("Preview only"), "{stdout}");
}

#[test]
fn migrate_configs_stdout_prints_generated_toml() {
    let td = tempdir().unwrap();
    fs::write(
        td.path().join(".yamllint"),
        "rules: { document-start: disable }\n",
    )
    .unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(td.path())
        .arg("--migrate-stdout"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("# "));
    assert!(stdout.contains("[lint.rules]"));
    assert!(!stdout.contains("Preview only"), "{stdout}");
}

#[test]
fn migrate_configs_write_with_delete_old_removes_source() {
    let td = tempdir().unwrap();
    let source = td.path().join(".yamllint");
    fs::write(&source, "rules: { document-start: disable }\n").unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(td.path())
        .arg("--migrate-write")
        .arg("--migrate-delete-old"));
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(!source.exists());
    assert!(td.path().join(".ryl.toml").exists());
}

// The user-global tests point XDG_CONFIG_HOME at a tempdir so they resolve the yamllint
// source and ryl target inside it, never touching the real config directory.
#[test]
fn migrate_user_config_write_creates_ryl_toml() {
    let td = tempdir().unwrap();
    let xdg = td.path();
    fs::create_dir_all(xdg.join("yamllint")).unwrap();
    fs::write(
        xdg.join("yamllint").join("config"),
        "rules: { key-duplicates: enable }\n",
    )
    .unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .env("XDG_CONFIG_HOME", xdg)
        .arg("--migrate-user-config")
        .arg("--migrate-write"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    let toml = fs::read_to_string(xdg.join("ryl").join("ryl.toml")).unwrap();
    assert!(toml.contains("key-duplicates = \"enable\""), "got: {toml}");
}

#[test]
fn migrate_user_config_dry_run_previews_without_writing() {
    let td = tempdir().unwrap();
    let xdg = td.path();
    fs::create_dir_all(xdg.join("yamllint")).unwrap();
    fs::write(
        xdg.join("yamllint").join("config"),
        "rules: { key-duplicates: enable }\n",
    )
    .unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .env("XDG_CONFIG_HOME", xdg)
        .arg("--migrate-user-config"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("config ->"),
        "preview line expected: {stdout}"
    );
    assert!(!xdg.join("ryl").join("ryl.toml").exists());
}

#[test]
fn migrate_user_config_absent_source_reports_message() {
    let td = tempdir().unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .env("XDG_CONFIG_HOME", td.path())
        .arg("--migrate-user-config"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("No user-global config migrated"),
        "got: {stdout}"
    );
}

#[test]
fn migrate_combined_project_and_user_config_in_one_run() {
    let td = tempdir().unwrap();
    let proj = td.path().join("proj");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join(".yamllint"),
        "rules: { key-duplicates: enable }\n",
    )
    .unwrap();
    let xdg = td.path().join("xdg");
    fs::create_dir_all(xdg.join("yamllint")).unwrap();
    fs::write(
        xdg.join("yamllint").join("config"),
        "rules: { key-duplicates: enable }\n",
    )
    .unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .env("XDG_CONFIG_HOME", &xdg)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(&proj)
        .arg("--migrate-user-config")
        .arg("--migrate-write"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(proj.join(".ryl.toml").exists(), "project config migrated");
    assert!(
        xdg.join("ryl").join("ryl.toml").exists(),
        "user-global migrated"
    );
}

#[test]
fn migrate_configs_missing_root_returns_usage_error() {
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg("/definitely/no/such/ryl/path"));
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(stderr.contains("migrate root does not exist"));
}

#[test]
fn migrate_combined_reports_absent_user_config_even_when_project_migrates() {
    let td = tempdir().unwrap();
    let proj = td.path().join("proj");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join(".yamllint"),
        "rules: { key-duplicates: enable }\n",
    )
    .unwrap();
    // XDG dir exists but holds no yamllint/config, so the user-global source is absent.
    let xdg = td.path().join("xdg");
    fs::create_dir_all(&xdg).unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .env("XDG_CONFIG_HOME", &xdg)
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(&proj)
        .arg("--migrate-user-config"));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains(".yamllint ->"),
        "project migrated: {stdout}"
    );
    assert!(
        stdout.contains("No user-global config migrated"),
        "absent user-global reported even though the project migrated: {stdout}"
    );
}

#[test]
fn migrate_rejects_positional_path() {
    let td = tempdir().unwrap();
    fs::create_dir(td.path().join("sub")).unwrap();
    fs::write(td.path().join("sub/.yamllint"), "rules: {}\n").unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    for trigger in ["--migrate-configs", "--migrate-user-config"] {
        let (code, _stdout, stderr) = run(Command::new(exe)
            .current_dir(td.path())
            .env("HOME", td.path())
            .env("XDG_CONFIG_HOME", td.path())
            .args([trigger, "--migrate-write", "sub"]));
        assert_eq!(code, 2, "{trigger}: stderr={stderr}");
        assert!(
            stderr.contains("--migrate-root") && !stderr.contains("deprecated"),
            "{trigger}: {stderr}"
        );
    }
    assert!(!td.path().join("sub/.ryl.toml").exists());
}

fn user_config_with_ignore_files(rules_yaml: &str) -> (tempfile::TempDir, PathBuf) {
    let td = tempdir().unwrap();
    let yamllint_dir = td.path().join("xdg").join("yamllint");
    let project = td.path().join("project");
    fs::create_dir_all(&yamllint_dir).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::write(yamllint_dir.join("config"), rules_yaml).unwrap();
    fs::write(yamllint_dir.join("ignores.txt"), "beside-source/\n").unwrap();
    fs::write(project.join("ignores.txt"), "from-cwd/\n").unwrap();
    (td, project)
}

#[test]
fn migrate_user_config_refuses_relative_rule_level_ignore_from_file() {
    let (td, project) = user_config_with_ignore_files(
        "rules:\n  key-duplicates:\n    ignore-from-file: ignores.txt\n",
    );
    let source = td.path().join("xdg").join("yamllint").join("config");
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .current_dir(&project)
        .env("XDG_CONFIG_HOME", td.path().join("xdg"))
        .args([
            "--migrate-user-config",
            "--migrate-write",
            "--migrate-delete-old",
        ]));
    assert_eq!(code, 2, "stdout={stdout} stderr={stderr}");
    assert!(
        stderr.contains("relative ignore-from-file `ignores.txt`"),
        "got: {stderr}"
    );
    assert!(
        stdout.contains("No user-global config migrated."),
        "got: {stdout}"
    );
    assert!(
        source.exists(),
        "a refused source is kept, even with --delete-old"
    );
}

#[test]
fn legacy_yaml_check_warns_unless_no_warnings() {
    let td = tempdir().unwrap();
    let config = td.path().join("lint.yaml");
    fs::write(&config, "rules: { trailing-spaces: enable }\n").unwrap();
    let file = td.path().join("a.yaml");
    fs::write(&file, "a: 1\n").unwrap();
    let check = |extra: &[&str]| {
        run(Command::new(env!("CARGO_BIN_EXE_ryl"))
            .arg("check")
            .args(extra)
            .arg("-c")
            .arg(&config)
            .arg(&file))
    };
    let (code, _, stderr) = check(&[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("yamllint YAML config is deprecated"),
        "{stderr}"
    );
    let (code, _, stderr) = check(&["--no-warnings"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "--no-warnings silences it: {stderr}");
}

#[test]
fn config_data_preset_shorthand_still_loads() {
    let td = tempdir().unwrap();
    let file = td.path().join("a.yaml");
    fs::write(&file, "a: 1\n").unwrap();
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args(["check", "-d", "relaxed"])
        .arg(&file));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stderr.contains("yamllint YAML config is deprecated"),
        "{stderr}"
    );
}

#[test]
fn migrate_configs_does_not_warn_about_its_own_source() {
    let td = tempdir().unwrap();
    fs::write(td.path().join(".yamllint"), "rules: { anchors: enable }\n").unwrap();
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--migrate-configs")
        .arg("--migrate-root")
        .arg(td.path()));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(!stderr.contains("deprecated"), "{stderr}");
}

#[test]
fn legacy_notice_beside_toml_is_reported_once_per_directory_walk() {
    let td = tempdir().unwrap();
    let project = td.path().join("p");
    fs::create_dir_all(project.join("sub")).unwrap();
    fs::write(
        project.join(".ryl.toml"),
        "[lint.rules]\nanchors = \"enable\"\n",
    )
    .unwrap();
    fs::write(project.join(".yamllint"), "rules: { anchors: enable }\n").unwrap();
    fs::write(project.join("a.yaml"), "a: 1\n").unwrap();
    fs::write(project.join("sub").join("b.yaml"), "b: 1\n").unwrap();
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .current_dir(&project)
        .env("HOME", td.path())
        .args(["check", "."]));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(
        stderr.matches("ignoring legacy YAML config").count(),
        1,
        "{stderr}"
    );
}

#[test]
fn a_dotdot_spelling_of_one_project_config_warns_once() {
    let td = tempdir().unwrap();
    let other = td.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(
        other.join(".yamllint.yaml"),
        "rules: { trailing-spaces: enable }\n",
    )
    .unwrap();
    fs::write(other.join("x.yaml"), "x: 1\n").unwrap();
    fs::write(other.join("y.yaml"), "y: 1\n").unwrap();
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .current_dir(&other)
        .env("HOME", td.path())
        .args(["check", "x.yaml", "../other/y.yaml"]));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert_eq!(
        stderr.matches("yamllint YAML config is deprecated").count(),
        1,
        "{stderr}"
    );
}

#[test]
fn the_config_file_hint_quotes_a_path_with_a_space() {
    let td = tempdir().unwrap();
    let dir = td.path().join("space dir");
    fs::create_dir_all(&dir).unwrap();
    let config = dir.join("lint.yaml");
    fs::write(&config, "rules: { trailing-spaces: enable }\n").unwrap();
    let file = td.path().join("a.yaml");
    fs::write(&file, "a: 1\n").unwrap();
    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_, _, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&config)
        .arg(&file));
    assert!(
        stderr.contains(&format!(
            "--migrate-root \"{}\"` with ryl {} or later and pass",
            config
                .display()
                .to_string()
                .replace(std::path::MAIN_SEPARATOR, "/"),
            env!("CARGO_PKG_VERSION")
        )),
        "{stderr}"
    );
}

/// Two projects whose `.yamllint` symlinks to one shared file anchored at `/nested/`.
#[cfg(unix)]
fn symlinked_projects() -> tempfile::TempDir {
    let td = tempdir().unwrap();
    fs::write(
        td.path().join("shared.yaml"),
        "ignore: /nested/skip.yaml\nrules: { trailing-spaces: enable }\n",
    )
    .unwrap();
    for project in ["a", "b"] {
        let nested = td.path().join(project).join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("skip.yaml"), "a: 1 \n").unwrap();
        std::os::unix::fs::symlink(
            "../shared.yaml",
            td.path().join(project).join(".yamllint"),
        )
        .unwrap();
    }
    td
}

#[cfg(unix)]
#[test]
fn a_symlinked_shared_config_anchors_at_each_project() {
    let td = symlinked_projects();
    let check = |inputs: &[&str]| {
        run(Command::new(env!("CARGO_BIN_EXE_ryl"))
            .current_dir(td.path())
            .env("HOME", td.path())
            .arg("check")
            .args(inputs))
    };
    let (code, stdout, stderr) = check(&["b/nested/skip.yaml"]);
    assert_eq!(
        code, 0,
        "ignored when checked alone: stdout={stdout} stderr={stderr}"
    );
    let (code, stdout, stderr) = check(&["a/nested/skip.yaml", "b/nested/skip.yaml"]);
    assert_eq!(
        code, 0,
        "ignored in both projects: stdout={stdout} stderr={stderr}"
    );
    assert_eq!(
        stderr.matches("yamllint YAML config is deprecated").count(),
        1,
        "one shared file warns once: {stderr}"
    );
    assert!(
        stderr.contains(
            "yamllint YAML config is deprecated; migration skips symlinks: edit the \
             link's target by hand"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("--migrate"), "{stderr}");
}
