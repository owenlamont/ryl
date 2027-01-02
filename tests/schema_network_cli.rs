use std::path::Path;
use std::process::Output;

fn run(dir: &Path, extra: &[&str]) -> Output {
    let canonical = dir.canonicalize().unwrap();
    let dir = canonical.as_path();
    crate::common::cli::ryl(dir)
        .args(["check", "-c"])
        .arg(dir.join(".ryl.toml"))
        .args(extra)
        .arg(dir.join("a.yaml"))
        .env("XDG_CONFIG_HOME", dir.join("user-config"))
        .env("RYL_SCHEMA_CACHE_DIR", dir.join("schema-cache"))
        .env_remove("RYL_SCHEMA_ALLOWED_ORIGINS")
        .env_remove("RYL_NO_CACHE")
        .env("RYL_CACHE_DIR", dir.join("lint-cache"))
        .env_remove("RYL_OFFLINE")
        .output()
        .unwrap()
}

fn project(url: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".ryl.toml"),
        format!("[[lint.rules.schema.schemas]]\nurl = '{url}'\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("a.yaml"), "{}\n").unwrap();
    dir
}

#[test]
fn ungranted_url_is_schema_named_exit_two_without_query_leaks() {
    let dir = project("https://schemas.example.org/root?token=secret");
    let output = run(dir.path(), &[]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("invalid config: schema"), "{stderr}");
    assert!(!stderr.contains("secret"), "{stderr}");
    #[cfg(feature = "schema-network")]
    assert!(stderr.contains("origin not granted"), "{stderr}");
    #[cfg(not(feature = "schema-network"))]
    assert!(stderr.contains("lacks network support"), "{stderr}");
    println!("ryl check: {stderr}");
}

#[cfg(feature = "schema-network")]
fn rejects_or_accepts(dir: &Path, args: &[&str], stdin: bool) -> Result<(), String> {
    let mut command = crate::common::cli::ryl(dir);
    command
        .current_dir(dir)
        .args(["check", "--offline", "--no-cache"])
        .args(args)
        .env("XDG_CONFIG_HOME", dir.join("user-config"))
        .env_remove("RYL_SCHEMA_ALLOWED_ORIGINS");
    if stdin {
        command
            .arg("-")
            .stdin(std::fs::File::open(dir.join("a.yaml")).unwrap());
    } else {
        command.arg(".");
    }
    let output = command.output().unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    match output.status.code() {
        Some(0) if text.is_empty() => Ok(()),
        code => Err(format!("{code:?} {text}")),
    }
}

#[cfg(feature = "schema-network")]
#[test]
fn flags_that_leave_the_schema_rule_off_never_load_a_remote_schema() {
    let remote = "[lint.rules]\nanchors = 'enable'\n\
                  [[lint.rules.schema.schemas]]\n\
                  url = 'https://schemas.example.org/root.json'\n";
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    std::fs::write(dir.join("a.yaml"), "{}\n").unwrap();
    std::fs::write(dir.join("other.toml"), remote).unwrap();
    for (discovered, config) in [
        (true, &[][..]),
        (false, &["-c", "other.toml"]),
        (false, &["-d", remote]),
    ] {
        if discovered {
            std::fs::write(dir.join(".ryl.toml"), remote).unwrap();
        }
        for stdin in [false, true] {
            for flags in [
                &["--disable", "schema"][..],
                &["--enable", "anchors"],
                &["--enable", "schema,anchors", "--disable", "schema"],
            ] {
                let args = [config, flags].concat();
                assert_eq!(rejects_or_accepts(dir, &args, stdin), Ok(()), "{args:?}");
            }
            for flags in [&[][..], &["--enable", "schema"], &["--disable", "anchors"]] {
                let args = [config, flags].concat();
                let error = rejects_or_accepts(dir, &args, stdin).unwrap_err();
                assert!(error.contains("invalid config: schema"), "{args:?} {error}");
            }
        }
    }
}

#[cfg(feature = "schema-network")]
#[test]
fn run_settings_load_without_fetching_a_remote_schema() {
    let dir = project("https://schemas.example.org/root.json");
    let empty = dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let check = || {
        let mut command = crate::common::cli::ryl(dir.path());
        command
            .args(["check", "--offline", "--no-cache"])
            .arg(&empty);
        crate::common::cli::run(&mut command)
    };
    assert_eq!(check(), (0, String::new(), String::new()));
    std::fs::write(empty.join("a.yaml"), "{}\n").unwrap();
    let (code, _, stderr) = check();
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("invalid config: schema"), "{stderr}");
}

#[cfg(feature = "schema-network")]
#[test]
fn a_missing_schema_file_is_rejected_even_with_the_rule_disabled() {
    let local = "[[lint.rules.schema.schemas]]\npath = 'gone.json'\n";
    let remote = "[[lint.rules.schema.schemas]]\n\
                  url = 'https://schemas.example.org/root.json'\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.yaml"), "{}\n").unwrap();
    for schemas in [&[local][..], &[local, remote], &[remote, local]] {
        let config = format!("[lint.rules]\nanchors = 'enable'\n{}", schemas.concat());
        std::fs::write(dir.path().join(".ryl.toml"), &config).unwrap();
        let error = rejects_or_accepts(dir.path(), &["--disable", "schema"], false);
        assert!(
            error.unwrap_err().contains("schema 'gone.json'"),
            "{config}"
        );
    }
}

#[cfg(feature = "schema-network")]
#[test]
fn progress_no_progress_offline_and_no_cache_flags_obey_gates() {
    let dir = project("https://127.0.0.1/root?token=secret");
    for (extra, progress, expected) in [
        (
            vec!["--schema-allow-origin", "https://127.0.0.1", "--no-cache"],
            true,
            "HTTPS request failed",
        ),
        (
            vec![
                "--schema-allow-origin",
                "https://127.0.0.1",
                "--no-progress",
                "--no-cache",
            ],
            false,
            "HTTPS request failed",
        ),
        (
            vec!["--schema-allow-origin", "https://127.0.0.1", "--offline"],
            false,
            "offline cache",
        ),
    ] {
        let output = run(dir.path(), &extra);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert_eq!(stderr.contains("Downloading schema"), progress, "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains("secret"), "{stderr}");
    }
}

#[cfg(feature = "schema-network")]
#[test]
fn offline_cli_reads_cache_but_no_cache_disables_both_cache_families() {
    use sha2::{Digest, Sha256};
    let url = "https://127.0.0.1/root.json";
    let dir = project(url);
    let hex = |input: &[u8]| -> String {
        Sha256::digest(input)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let cache = dir.path().join("schema-cache");
    std::fs::create_dir(&cache).unwrap();
    let metadata = serde_json::json!({"url":url, "sha256":hex(b"true"), "fetched":0});
    std::fs::write(cache.join(hex(url.as_bytes())), format!("{metadata}\ntrue"))
        .unwrap();
    let output = run(
        dir.path(),
        &["--schema-allow-origin", "https://127.0.0.1", "--offline"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut fresh = metadata;
    fresh["fetched"] = serde_json::json!(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );
    std::fs::write(cache.join(hex(url.as_bytes())), format!("{fresh}\ntrue")).unwrap();
    let online = run(dir.path(), &["--schema-allow-origin", "https://127.0.0.1"]);
    assert!(
        online.status.success(),
        "{}",
        String::from_utf8_lossy(&online.stderr)
    );
    assert!(!String::from_utf8_lossy(&online.stderr).contains("Downloading schema"));
    let output = run(
        dir.path(),
        &[
            "--schema-allow-origin",
            "https://127.0.0.1",
            "--offline",
            "--no-cache",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("schema cache reads are disabled"),
        "{stderr}"
    );
    assert!(stderr.contains("remove --no-cache"), "{stderr}");
    let output = crate::common::cli::ryl(dir.path())
        .args(["check", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(
        help.contains("both the file result cache and the schema cache"),
        "{help}"
    );
}

#[cfg(feature = "lsp")]
#[test]
fn server_configuration_defers_remote_associations_before_network() {
    let dir = project("https://schemas.example.org/root.json");
    let context = ryl::config::discover_config_with(
        &[],
        &ryl::config::Overrides {
            config_file: Some(dir.path().join(".ryl.toml")),
            config_data: None,
        },
        &ryl::config::LocalSchemasEnv,
    )
    .unwrap();
    assert!(context.config.needs_remote_preparation());
    use ryl::config::Env as _;
    assert_eq!(
        ryl::config::LocalSchemasEnv.home_dir(),
        ryl::config::SystemEnv.home_dir(),
        "the server reads the same home directory as the CLI whatever XDG_CONFIG_HOME holds"
    );
}

#[cfg(all(target_os = "linux", feature = "schema-network"))]
#[test]
fn terminal_preparation_status_cancels_cleanly_on_fast_offline_failure() {
    let dir = project("https://127.0.0.1/root.json");
    let quote =
        |path: &Path| format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"));
    let command = format!(
        "{} check -c {} --schema-allow-origin https://127.0.0.1 --offline {}",
        quote(Path::new(env!("CARGO_BIN_EXE_ryl"))),
        quote(&dir.path().join(".ryl.toml")),
        quote(&dir.path().join("a.yaml"))
    );
    let output = std::process::Command::new("script")
        .args(["-q", "-e", "-c", &command, "/dev/null"])
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("RYL_SCHEMA_CACHE_DIR", dir.path().join("cache"))
        .env_remove("RYL_SCHEMA_ALLOWED_ORIGINS")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stdout).contains("offline cache"));
}

#[cfg(feature = "schema-network")]
#[test]
fn invalid_cli_origin_grant_is_a_schema_named_config_error() {
    let dir = project("https://schemas.example.org/root.json");
    let output = run(
        dir.path(),
        &["--schema-allow-origin", "http://schemas.example.org"],
    );
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{error}");
    assert!(error.contains("schema"), "{error}");
    assert!(error.contains("require HTTPS"), "{error}");
}

#[test]
fn malformed_pin_values_do_not_leak_url_queries_in_toml_key_paths() {
    for token in ["secret", "secret with spaces", "secret`part"] {
        let dir = project("https://schemas.example.org/root");
        std::fs::write(dir.path().join(".ryl.toml"), format!("[lint.rules.schema.pins]\n'https://user:password@schemas.example.org/root?token={token}' = 42\n")).unwrap();
        let output = run(dir.path(), &[]);
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{error}");
        assert!(error.contains("expected a string"), "{error}");
        assert!(!error.contains("secret"), "{error}");
        assert!(!error.contains("password"), "{error}");
    }
}
