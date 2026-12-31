use std::path::PathBuf;

use ryl::config::{Overrides, discover_config, discover_config_with};

use crate::common;
use common::fake_env::FakeEnv;

#[test]
fn child_ignore_patterns_replace_parent_entries() {
    let root = PathBuf::from("/workspace");
    let base_cfg = root.join("base.yml");
    let child_cfg = root.join("child.yml");

    let env = FakeEnv::new()
        .with_cwd(root.clone())
        .with_file(base_cfg.clone(), "rules: {}\nignore: ['parent.yaml']\n")
        .with_file(
            child_cfg.clone(),
            "extends: base.yml\nignore: ['child.yaml']\nrules: {}\n",
        );

    let ctx = discover_config_with(
        &[],
        &Overrides {
            config_file: Some(child_cfg),
            config_data: None,
        },
        &env,
    )
    .expect("child config should parse");

    let base_dir = ctx.base_dir.clone();
    assert!(
        ctx.config
            .is_file_ignored(&base_dir.join("child.yaml"), &base_dir),
        "child.yaml should be ignored by child config"
    );
    assert!(
        !ctx.config
            .is_file_ignored(&base_dir.join("parent.yaml"), &base_dir),
        "parent.yaml should not use parent ignore entries"
    );
}

#[test]
fn child_ignore_from_file_replaces_parent_patterns() {
    let root = PathBuf::from("/workspace");
    let base_cfg = root.join("base.yml");
    let child_cfg = root.join("child.yml");
    let ignore_file = root.join("child.ignore");

    let env = FakeEnv::new()
        .with_cwd(root.clone())
        .with_file(base_cfg.clone(), "rules: {}\nignore: ['parent.yaml']\n")
        .with_file(
            child_cfg.clone(),
            "extends: base.yml\nignore-from-file: child.ignore\nrules: {}\n",
        )
        .with_file(ignore_file.clone(), "child.yaml\n");

    let ctx = discover_config_with(
        &[],
        &Overrides {
            config_file: Some(child_cfg),
            config_data: None,
        },
        &env,
    )
    .expect("child config should parse");

    let base_dir = ctx.base_dir.clone();
    assert!(
        ctx.config
            .is_file_ignored(&base_dir.join("child.yaml"), &base_dir),
        "child.yaml should respect child ignore-from-file entries"
    );
    assert!(
        !ctx.config
            .is_file_ignored(&base_dir.join("parent.yaml"), &base_dir),
        "parent ignores should be replaced by child ignore-from-file"
    );
}

#[test]
fn cwd_relative_base_anchors_ignore_for_absolute_paths() {
    let ctx = discover_config(
        &[],
        &Overrides {
            config_file: None,
            config_data: Some("ignore: ['dir/ignore-*.yml']\nrules: {}\n".into()),
        },
    )
    .expect("inline config should parse");
    let cwd = std::env::current_dir().expect("cwd");
    let ignored = |path: PathBuf| ctx.config.is_file_ignored(&path, &ctx.base_dir);
    assert!(ignored(cwd.join("dir/ignore-me.yml")));
    assert!(
        !ignored(cwd.join("ignore-me.yml")),
        "the glob is anchored at the cwd"
    );
    assert!(
        !ignored(std::env::temp_dir().join("dir/ignore-me.yml")),
        "a path outside the cwd matches on its file name alone"
    );
}

#[test]
fn relative_rule_level_ignore_from_file_is_reported() {
    let env = FakeEnv::new()
        .with_cwd("/proj")
        .with_file(
            "/proj/.yamllint",
            "rules:\n  key-duplicates:\n    ignore-from-file: skip.txt\n",
        )
        .with_file("/proj/skip.txt", "a.yaml\n")
        .with_exists("/proj/a.yaml");
    let ctx = discover_config_with(
        &[PathBuf::from("/proj/a.yaml")],
        &Overrides::default(),
        &env,
    )
    .expect("config loads");
    assert!(ctx.config.has_relative_rule_level_ignore_from_file());
}

#[test]
fn rule_ignore_from_file_takes_the_place_of_rule_ignore() {
    let root = PathBuf::from("/workspace");
    let ignored = |base: &str, child: &str| {
        let env = FakeEnv::new()
            .with_cwd(root.clone())
            .with_file(root.join("parent.ignore"), "parent.yaml\n")
            .with_file(root.join("child.ignore"), "child.yaml\n")
            .with_file(root.join("base.yml"), format!("rules:\n  colons:\n{base}"))
            .with_file(
                root.join("child.yml"),
                format!("extends: base.yml\nrules:\n  colons:\n{child}"),
            );
        let ctx = discover_config_with(
            &[],
            &Overrides {
                config_file: Some(root.join("child.yml")),
                config_data: None,
            },
            &env,
        )
        .expect("child config should parse");
        ["parent.yaml", "child.yaml"].map(|file| {
            ctx.config
                .is_rule_ignored("colons", &root.join(file), &ctx.base_dir)
        })
    };
    let ignore = |file: &str| format!("    ignore: ['{file}']\n");
    let from_file = |file: &str| format!("    ignore-from-file: {file}\n");

    assert_eq!(
        ignored(&ignore("parent.yaml"), &from_file("child.ignore")),
        [false, true],
        "a child's ignore-from-file replaces the ignore it inherits"
    );
    assert_eq!(
        ignored(&from_file("parent.ignore"), &ignore("child.yaml")),
        [true, false],
        "an inherited ignore-from-file outranks the child's ignore"
    );
    assert_eq!(
        ignored(
            "    level: error\n",
            &(ignore("parent.yaml") + &from_file("child.ignore"))
        ),
        [false, true],
        "ignore-from-file outranks ignore in the same rule"
    );
}
