use std::path::PathBuf;

use ryl::config::{
    Env, FormatEnv, LocalSchemasEnv, Overrides, SystemEnv, discover_config_with,
    discover_per_file_with,
};
use tempfile::tempdir;

use crate::common;
use common::fake_env::FakeEnv;

fn cfg_rules_empty() -> String {
    "rules: {}\n".to_string()
}

#[test]
fn shim_inline_config_path() {
    let env = FakeEnv::default().with_cwd("/home/user");
    let ctx = discover_config_with(
        &[],
        &Overrides {
            config_file: None,
            config_data: Some(cfg_rules_empty()),
        },
        &env,
    )
    .unwrap();
    assert!(ctx.config.rule_names().is_empty());
    assert_eq!(ctx.base_dir, PathBuf::from("/home/user"));
    assert!(ctx.source.is_none());
}

#[test]
fn shim_file_config_path_with_parent_none_uses_cwd() {
    let env = FakeEnv::default()
        .with_cwd("/work")
        .with_file("", cfg_rules_empty());
    let ctx = discover_config_with(
        &[],
        &Overrides {
            config_file: Some(PathBuf::from("")),
            config_data: None,
        },
        &env,
    )
    .unwrap();
    assert_eq!(ctx.base_dir, PathBuf::from("/work"));
    assert_eq!(ctx.source.unwrap(), PathBuf::from(""));
}

#[test]
fn shim_env_var_points_to_file_base_dir_from_cwd() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_file("", cfg_rules_empty())
        .with_var("YAMLLINT_CONFIG_FILE", "");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.base_dir, PathBuf::from("/tmp/cwd"));
    assert_eq!(ctx.source.unwrap(), PathBuf::from(""));
}

#[test]
fn shim_env_var_with_tilde_expands_home() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_home("/home/tester")
        .with_var("YAMLLINT_CONFIG_FILE", "~/.config/yamllint/custom.yml")
        .with_file(
            "/home/tester/.config/yamllint/custom.yml",
            cfg_rules_empty(),
        );
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(
        ctx.source.unwrap(),
        PathBuf::from("/home/tester/.config/yamllint/custom.yml")
    );
}

#[test]
fn shim_env_var_tilde_alone_uses_home_directory() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_home("/home/tester")
        .with_var("YAMLLINT_CONFIG_FILE", "~")
        .with_file("/home/tester", cfg_rules_empty());
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.source.unwrap(), PathBuf::from("/home/tester"));
}

#[test]
fn shim_env_var_tilde_without_home_keeps_literal_path() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_var("YAMLLINT_CONFIG_FILE", "~/.config/yamllint/custom.yml")
        .with_file("~/.config/yamllint/custom.yml", cfg_rules_empty());
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(
        ctx.source.unwrap(),
        PathBuf::from("~/.config/yamllint/custom.yml")
    );
}

#[test]
fn shim_env_var_rejects_toml_target_pointing_at_native_config() {
    // YAMLLINT_CONFIG_FILE is yamllint's env var (YAML configs only). A `.toml` target
    // used to load as a ryl-native config; it must now error and steer the user to
    // -c / project discovery instead of silently loading TOML.
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_file(
            "/proj/ryl.toml",
            "[lint.rules]\nkey-duplicates = 'enable'\n",
        )
        .with_var("YAMLLINT_CONFIG_FILE", "/proj/ryl.toml");
    let err = discover_config_with(&[], &Overrides::default(), &env).unwrap_err();
    assert!(
        err.contains("YAMLLINT_CONFIG_FILE") && err.contains("--config-file"),
        "expected an actionable TOML-rejection error, got: {err}"
    );
}

#[test]
fn system_env_home_dir_accessible() {
    let env = SystemEnv;
    let _ = env.home_dir();
}

#[test]
fn shim_env_var_userprofile_handles_windows_tilde_backslash() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_var("USERPROFILE", "/profiles/user")
        .with_var("YAMLLINT_CONFIG_FILE", "~\\config.yml")
        .with_file("/profiles/user/config.yml", cfg_rules_empty());
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(
        ctx.source.unwrap(),
        PathBuf::from("/profiles/user/config.yml")
    );
}

#[test]
fn shim_project_config_discovered_from_inputs() {
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_file("/proj/.yamllint", cfg_rules_empty())
        .with_exists("/proj/.yamllint")
        .with_exists("/proj/file.yaml");
    let ctx = discover_config_with(
        &[PathBuf::from("/proj/file.yaml")],
        &Overrides::default(),
        &env,
    )
    .unwrap();
    assert_eq!(ctx.base_dir, PathBuf::from("/proj"));
    assert!(ctx.source.unwrap().ends_with(".yamllint"));
}

#[test]
fn shim_yamllint_user_global_config_applies_when_no_project_or_env() {
    // The yamllint-compat path resolves via XDG_CONFIG_HOME (or ~/.config), matching
    // yamllint itself, not the platform-native config dir.
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_var("XDG_CONFIG_HOME", "/xdg")
        .with_file("/xdg/yamllint/config", cfg_rules_empty())
        .with_exists("/xdg/yamllint/config");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert!(ctx.source.unwrap().ends_with("yamllint/config"));
}

#[test]
fn shim_ryl_user_global_toml_applies_when_no_project_or_env() {
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_config_dir("/xdg")
        .with_file(
            "/xdg/ryl/ryl.toml",
            "[lint.rules]\nkey-duplicates = 'enable'\n",
        )
        .with_exists("/xdg/ryl/ryl.toml");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.source.unwrap(), PathBuf::from("/xdg/ryl/ryl.toml"));
    // Confirms the file was parsed as TOML (a `[lint.rules]` table), not YAML.
    assert!(
        ctx.config
            .rule_names()
            .iter()
            .any(|r| r == "key-duplicates")
    );
}

#[test]
fn shim_ryl_user_global_prefers_dotfile_over_plain() {
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_config_dir("/xdg")
        .with_file(
            "/xdg/ryl/.ryl.toml",
            "[lint.rules]\nkey-duplicates = 'enable'\n",
        )
        .with_exists("/xdg/ryl/.ryl.toml")
        .with_file(
            "/xdg/ryl/ryl.toml",
            "[lint.rules]\ntrailing-spaces = 'enable'\n",
        )
        .with_exists("/xdg/ryl/ryl.toml");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.source.unwrap(), PathBuf::from("/xdg/ryl/.ryl.toml"));
    // The dotfile's own contents loaded (key-duplicates, not ryl.toml's trailing-spaces),
    // so the dotfile won by being read, not merely by appearing first in the path list.
    let rules = ctx.config.rule_names();
    assert!(
        rules.iter().any(|r| r == "key-duplicates")
            && !rules.iter().any(|r| r == "trailing-spaces"),
        "expected .ryl.toml contents to load, got {rules:?}"
    );
}

#[test]
fn shim_ryl_user_global_takes_precedence_over_yamllint() {
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_config_dir("/xdg")
        .with_var("XDG_CONFIG_HOME", "/xdg")
        .with_file(
            "/xdg/ryl/ryl.toml",
            "[lint.rules]\nkey-duplicates = 'enable'\n",
        )
        .with_exists("/xdg/ryl/ryl.toml")
        .with_file("/xdg/yamllint/config", cfg_rules_empty())
        .with_exists("/xdg/yamllint/config");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.source.unwrap(), PathBuf::from("/xdg/ryl/ryl.toml"));
}

#[test]
fn shim_ryl_user_global_unreadable_config_errors() {
    // The ryl-native config exists but cannot be read: discovery must surface the error
    // rather than silently falling through to the yamllint path or the empty default.
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_config_dir("/xdg")
        .with_exists("/xdg/ryl/ryl.toml");
    let err = discover_config_with(&[], &Overrides::default(), &env).unwrap_err();
    assert!(err.contains("failed to read"), "unexpected error: {err}");
}

#[test]
fn shim_yamllint_user_global_falls_back_to_home_config_without_xdg() {
    // With no XDG_CONFIG_HOME, yamllint's user-global lives at ~/.config/yamllint/config
    // on every platform (not the native config dir); config_dir is unset here, which also
    // exercises the ryl-native path returning None before the yamllint fallback.
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_home("/home/tester")
        .with_file("/home/tester/.config/yamllint/config", cfg_rules_empty())
        .with_exists("/home/tester/.config/yamllint/config");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(
        ctx.source.unwrap(),
        PathBuf::from("/home/tester/.config/yamllint/config")
    );
}

#[test]
fn shim_user_global_missing_falls_back_to_default() {
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_config_dir("/xdg-none");
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert!(ctx.source.is_none());
    // default preset filters by extension
    assert!(
        ctx.config
            .is_yaml_candidate(&PathBuf::from("x.yaml"), &ctx.base_dir)
    );
}

#[test]
fn shim_systemenv_read_error_is_mapped() {
    let env = SystemEnv;
    let err = discover_config_with(
        &[],
        &Overrides {
            config_file: Some(PathBuf::from("no_such_file.yml")),
            config_data: None,
        },
        &env,
    )
    .unwrap_err();
    assert!(err.contains("failed to read config file"));
}

#[test]
fn shim_systemenv_read_success_is_used() {
    let td = tempfile::tempdir().unwrap();
    let cfgp = td.path().join("ok.yml");
    std::fs::write(&cfgp, "rules: {}\n").unwrap();
    let env = SystemEnv;
    let ctx = discover_config_with(
        &[],
        &Overrides {
            config_file: Some(cfgp.clone()),
            config_data: None,
        },
        &env,
    )
    .unwrap();
    assert!(ctx.source.unwrap().ends_with("ok.yml"));
}

#[test]
fn system_env_read_invalid_encoding_reports_error() {
    let td = tempdir().unwrap();
    let path = td.path().join("bad.yml");
    std::fs::write(&path, [0xFFu8, 0xFE, 0x00]).unwrap();
    let env = SystemEnv;
    let err = env.read_to_string(&path).unwrap_err();
    assert!(err.contains("invalid"));
}

#[test]
fn format_and_server_env_keep_system_io_with_distinct_schema_policies() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[format]\n").unwrap();
    for env in [&FormatEnv as &dyn Env, &LocalSchemasEnv] {
        assert_eq!(env.home_dir(), SystemEnv.home_dir());
        assert_eq!(env.config_dir(), SystemEnv.config_dir());
        assert_eq!(env.current_dir(), SystemEnv.current_dir());
        assert_eq!(env.env_var("PATH"), SystemEnv.env_var("PATH"));
        assert!(env.path_exists(&path));
        assert_eq!(env.read_to_string(&path).unwrap(), "[format]\n");
    }
    assert!(!FormatEnv.prepare_lint_schemas());
    assert!(FormatEnv.remote_schemas());
    assert!(LocalSchemasEnv.prepare_lint_schemas());
    assert!(!LocalSchemasEnv.remote_schemas());
}

#[test]
fn shim_env_var_tilde_slash_only_returns_home() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_var("HOME", "/home/tester")
        .with_var("YAMLLINT_CONFIG_FILE", "~/")
        .with_file("/home/tester", cfg_rules_empty());
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.source.unwrap(), PathBuf::from("/home/tester"));
}

#[test]
fn shim_env_var_tilde_backslash_only_returns_home() {
    let env = FakeEnv::default()
        .with_cwd("/tmp/cwd")
        .with_var("USERPROFILE", "/profiles/user")
        .with_var("YAMLLINT_CONFIG_FILE", "~\\")
        .with_file("/profiles/user", cfg_rules_empty());
    let ctx = discover_config_with(&[], &Overrides::default(), &env).unwrap();
    assert_eq!(ctx.source.unwrap(), PathBuf::from("/profiles/user"));
}

#[test]
fn shim_discover_per_file_uses_project_else_user_global_else_default() {
    let env = FakeEnv::default()
        .with_cwd("/wd")
        .with_var("XDG_CONFIG_HOME", "/xdg")
        .with_file("/xdg/yamllint/config", cfg_rules_empty())
        .with_exists("/xdg/yamllint/config");
    // No project config, so user-global applies
    let file = PathBuf::from("/proj/no_config/file.yaml");
    let ctx = discover_per_file_with(&file, &env).unwrap();
    assert!(ctx.source.unwrap().ends_with("yamllint/config"));
}
