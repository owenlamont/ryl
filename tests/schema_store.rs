#![cfg(feature = "schema-network")]
//! Schemas picked by file name; no test reaches the network.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ryl::config::{ConfigContext, Overrides, SourceKind, discover_config_with};
use ryl::rules::schema::net::{Clock, Dependencies, Error, Transport};
use ryl::rules::schema::store::{entries, matches};
use serde_json::{Value, json};
use url::Url;

use crate::common::fake_env::FakeEnv;

const WORKFLOW: &str = "https://www.schemastore.org/github-workflow.json";
const ENABLED: &str = "[lint.rules]\nschema = 'enable'\n";

struct Now;
impl Clock for Now {
    fn unix_seconds(&self) -> u64 {
        1
    }
    fn monotonic(&self) -> Duration {
        Duration::ZERO
    }
}

#[derive(Default)]
struct Site {
    schemas: Mutex<BTreeMap<String, Value>>,
    calls: Mutex<Vec<String>>,
}
impl Transport for Site {
    fn get(&self, url: &Url, _: Duration, _: usize) -> Result<Vec<u8>, Error> {
        self.calls.lock().unwrap().push(url.to_string());
        let schemas = self.schemas.lock().unwrap();
        let schema = schemas.get(url.as_str());
        schema.map_or_else(
            || Err(Error::transport(url)),
            |schema| Ok(schema.to_string().into_bytes()),
        )
    }
}

struct Project {
    dir: tempfile::TempDir,
    site: Arc<Site>,
    env: FakeEnv,
}
impl Project {
    /// A project whose user turned lookup on and granted no origin.
    fn new(schemas: &[(&str, Value)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let site = Arc::new(Site::default());
        for (url, schema) in schemas {
            let mut stored = site.schemas.lock().unwrap();
            stored.insert((*url).to_owned(), schema.clone());
        }
        let env = FakeEnv::new()
            .with_cwd(dir.path())
            .with_var("RYL_SCHEMA_STORE", "1")
            .with_var("RYL_NO_CACHE", "1")
            .with_schema_dependencies(Dependencies {
                transport: site.clone(),
                clock: Arc::new(Now),
                budget: Arc::default(),
                filesystem: Arc::new(
                    ryl::rules::schema::net::cache_io::SystemFileSystem,
                ),
                lock_wait: Duration::ZERO,
            });
        Self { dir, site, env }
    }

    fn config(&self, content: &str) -> Result<ConfigContext, String> {
        let overrides = Overrides {
            config_file: None,
            config_data: Some(content.to_owned()),
        };
        discover_config_with(&[], &overrides, &self.env)
    }

    fn lint_with(
        &self,
        context: &ConfigContext,
        file: &str,
        text: &str,
    ) -> Vec<String> {
        let path = self.dir.path().join(file);
        let (base, kind) = (&context.base_dir, SourceKind::Yaml);
        let config = context
            .config
            .document_schemas(text, Some(&path), base, kind, &self.env)
            .unwrap();
        ryl::lint_str(text, &path, &config, base)
            .into_iter()
            .map(|problem| problem.message)
            .collect()
    }

    fn lint(&self, config: &str, file: &str, text: &str) -> Vec<String> {
        self.lint_with(&self.config(config).unwrap(), file, text)
    }

    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.site.calls.lock().unwrap())
    }
}

fn names(path: &str) -> Vec<&'static str> {
    matches(Path::new(path))
        .iter()
        .map(|entry| entry.name)
        .collect()
}

#[test]
fn every_listed_pattern_selects_its_own_entry() {
    let mut roots = BTreeSet::new();
    for entry in entries() {
        assert!(roots.insert(entry.addresses[0]), "{entry:?}");
        for address in &entry.addresses {
            let url = Url::parse(address).unwrap();
            assert_eq!((url.scheme(), url.as_str()), ("https", *address));
        }
        for pattern in entry.patterns.iter().filter(|p| !p.starts_with('!')) {
            let example = pattern
                .replace("**/", "a/b/")
                .replace("**", "x")
                .replace(['*', '?'], "x");
            let path = format!("/project/{example}");
            assert!(names(&path).contains(&entry.name), "{pattern}: {path}");
        }
    }
    assert!(roots.len() > 500);
}

#[test]
fn listed_patterns_follow_schemastore_semantics() {
    for (path, expected) in [
        ("/p/.github/workflows/ci.yml", &["GitHub Workflow"][..]),
        ("/p/.github/workflows/nested/ci.yml", &[]),
        ("/p/workflows/ci.yml", &[]),
        ("/p/compose.yaml", &["docker-compose.yml"]),
        (
            "/p/.devcontainer/deep/compose.yaml",
            &["docker-compose.yml"],
        ),
        ("/p/chart.yaml", &[]),
        (
            "/p/.github/ISSUE_TEMPLATE/bug.yml",
            &["GitHub Issue Template forms"],
        ),
        (
            "/p/.github/ISSUE_TEMPLATE/config.yml",
            &["GitHub Issue Template configuration"],
        ),
        ("/p/settings.yaml", &[]),
    ] {
        assert_eq!(names(path), expected, "{path}");
    }
}

#[test]
fn a_listed_schema_is_fetched_without_a_grant_and_checks_the_file() {
    let project = Project::new(&[(WORKFLOW, json!({"required": ["on"]}))]);
    let found = project.lint(ENABLED, ".github/workflows/ci.yml", "a: 1\n");
    assert_eq!(found, ["\"on\" is a required property"]);
    assert_eq!(project.calls(), [WORKFLOW]);
    assert_eq!(project.lint(ENABLED, "other.yaml", "a: 1\n"), [""; 0]);
    assert!(project.calls().is_empty());
}

#[test]
fn one_run_loads_a_listed_schema_once() {
    let project = Project::new(&[(WORKFLOW, json!(false))]);
    let context = project.config(ENABLED).unwrap();
    for file in [".github/workflows/a.yml", ".github/workflows/b.yml"] {
        assert_eq!(project.lint_with(&context, file, "a: 1\n").len(), 1);
    }
    assert_eq!(project.calls(), [WORKFLOW]);
}

#[test]
fn command_line_changes_keep_the_loaded_schemas() {
    let project = Project::new(&[(WORKFLOW, json!(false))]);
    let mut context = project.config(ENABLED).unwrap();
    let file = ".github/workflows/a.yml";
    assert_eq!(project.lint_with(&context, file, "a: 1\n").len(), 1);
    ryl::cli_support::CliConfigFlags::default()
        .apply(&mut context.config, project.dir.path())
        .unwrap();
    assert_eq!(project.lint_with(&context, file, "a: 1\n").len(), 1);
    assert_eq!(project.calls(), [WORKFLOW]);
}

#[test]
fn only_addresses_of_the_matched_entry_are_approved() {
    let meta = matches(Path::new("/p/meta/main.yml"));
    let [root, part] = meta[0].addresses[..] else {
        panic!("{meta:?}")
    };
    let project = Project::new(&[
        (root, json!({"$ref": part})),
        (part, json!({"type": "integer"})),
    ]);
    assert_eq!(project.lint(ENABLED, "meta/main.yml", "a: 1\n").len(), 1);
    assert_eq!(project.calls(), [root, part]);

    let neighbour = "https://www.schemastore.org/chart.json";
    let project = Project::new(&[
        (WORKFLOW, json!({"$ref": neighbour})),
        (neighbour, json!(true)),
    ]);
    let found = project.lint(ENABLED, ".github/workflows/ci.yml", "a: 1\n");
    assert_eq!(found.len(), 1);
    for part in [
        "cannot validate",
        "GitHub Workflow",
        neighbour,
        "origin not granted",
    ] {
        assert!(found[0].contains(part), "{part}: {found:?}");
    }
    assert_eq!(project.calls(), [WORKFLOW]);
}

#[test]
fn directives_then_associations_come_before_lookup() {
    let project = Project::new(&[(WORKFLOW, json!(false))]);
    std::fs::write(project.dir.path().join("own.json"), "true").unwrap();
    std::fs::create_dir_all(project.dir.path().join(".github/workflows")).unwrap();
    let file = ".github/workflows/ci.yml";
    let associated = "[[lint.rules.schema.schemas]]\npath = 'own.json'\n";
    let directives = "[lint.rules.schema]\ndirectives = true\n";
    let disabled = "# ryl disable-file\na: 1\n";
    for (config, text) in [
        (associated, "a: 1\n"),
        (directives, "# $schema: none\na: 1\n"),
        (directives, "# $schema: ../../own.json\na: 1\n"),
        (ENABLED, disabled),
    ] {
        assert_eq!(project.lint(config, file, text), [""; 0], "{config}{text}");
        assert!(project.calls().is_empty(), "{config}{text}");
    }
    for text in ["# $schema: none\na: 1\n---\nb: 1\n", "# $schema:\na: 1\n"] {
        let project = Project::new(&[(WORKFLOW, json!(false))]);
        assert_eq!(project.lint(directives, file, text).len(), 1, "{text}");
        assert_eq!(project.calls(), [WORKFLOW], "{text}");
    }
}

#[test]
fn several_matches_use_none_and_name_the_association_to_add() {
    let project = Project::new(&[]);
    let found = project.lint(ENABLED, "plugin.yml", "a: 1\n");
    assert_eq!(found.len(), 1);
    for part in [
        "Bukkit plugin.yml (https://www.schemastore.org/bukkit-plugin.json)",
        "BungeeCord plugin.yml",
        "PocketMine plugin.yml",
        "[[lint.rules.schema.schemas]]",
        "files = [\"plugin.yml\"]",
    ] {
        assert!(found[0].contains(part), "{part}: {found:?}");
    }
    assert!(project.calls().is_empty());
}

#[test]
fn only_the_user_can_turn_lookup_on() {
    let mut project = Project::new(&[(WORKFLOW, json!(false))]);
    let file = ".github/workflows/ci.yml";
    let quoted = "[lint.rules]\nquoted-strings = 'disable'\ntruthy = 'enable'\n";
    assert_eq!(project.lint(quoted, file, "a: 1\n"), [""; 0]);
    project.env = project.env.with_var("RYL_SCHEMA_STORE", "0");
    assert_eq!(project.lint(ENABLED, file, "a: 1\n"), [""; 0]);
    assert!(project.calls().is_empty());
    for config in [
        "[lint.rules.schema]\nschema-store = true\n",
        "schema-store = true\n",
        "rules: {schema: {schema-store: true}}\n",
    ] {
        assert!(project.config(config).is_err(), "{config}");
    }
}

#[test]
fn offline_lookup_reports_the_file_without_a_request() {
    let mut project = Project::new(&[(WORKFLOW, json!(true))]);
    project.env = project.env.with_var("RYL_OFFLINE", "1");
    let found = project.lint(ENABLED, ".github/workflows/ci.yml", "a: 1\n");
    assert!(found[0].contains("unavailable offline"), "{found:?}");
    assert!(project.calls().is_empty());
}

fn check(
    dir: &Path,
    user: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> (Option<i32>, String) {
    let output = crate::common::cli::ryl(dir)
        .current_dir(dir)
        .args(["check", "--offline", "--output-format", "parsable"])
        .args(args)
        .arg(".")
        .env("XDG_CONFIG_HOME", user.join("config"))
        .env("XDG_CACHE_HOME", user.join("cache"))
        .env("RYL_SCHEMA_CACHE_DIR", user.join("schemas"))
        .env_remove("RYL_NO_CACHE")
        .env_remove("RYL_SCHEMA_STORE")
        .envs(envs.iter().copied())
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.code(), String::from_utf8(text).unwrap())
}

#[test]
fn the_lint_cache_separates_lookup_and_never_keeps_a_failed_one() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let user = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join(".ryl.toml"), ENABLED).unwrap();
    std::fs::write(root.join("Chart.yaml"), "a: 1\n").unwrap();
    let stored = || {
        walk(&root.join(".ryl_cache"))
            .iter()
            .filter(|path| path.extension().is_some_and(|name| name == "postcard"))
            .count()
    };
    assert_eq!(check(&root, user.path(), &[], &[]).0, Some(0));
    assert_eq!(stored(), 1);
    for _ in 0..2 {
        let (code, text) = check(&root, user.path(), &["--schema-store"], &[]);
        assert_eq!(code, Some(1), "{text}");
        assert_eq!(text.matches("not available in offline cache").count(), 1);
        assert_eq!(stored(), 1);
    }

    let url = "https://www.schemastore.org/chart.json";
    let hex = |input: &[u8]| -> String {
        let digest = Sha256::digest(input);
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    };
    let body = br#"{"required": ["name"]}"#;
    let header = json!({"url": url, "sha256": hex(body), "fetched": 0}).to_string();
    let cached = [header.as_bytes(), b"\n", body].concat();
    std::fs::create_dir_all(user.path().join("schemas")).unwrap();
    std::fs::write(
        user.path().join("schemas").join(hex(url.as_bytes())),
        cached,
    )
    .unwrap();
    for (args, envs) in [
        (&["--schema-store"][..], &[][..]),
        (&[], &[("RYL_SCHEMA_STORE", "1")]),
    ] {
        let (code, text) = check(&root, user.path(), args, envs);
        assert_eq!(code, Some(1), "{text}");
        assert!(text.contains("\"name\" is a required property"), "{text}");
        assert_eq!(stored(), 2);
    }
    assert_eq!(check(&root, user.path(), &[], &[]).0, Some(0));
}

#[test]
fn lookup_follows_the_rules_the_command_line_leaves_on() {
    let unavailable = "not available in offline cache";
    let other_rule = "[lint.rules]\nanchors = 'enable'\n";
    for (discovered, config) in [
        (None, &[][..]),
        (Some(other_rule), &[]),
        (None, &["-c", "other.toml"]),
        (None, &["-d", other_rule]),
    ] {
        for enabled in ["schema", "ALL"] {
            let dir = tempfile::tempdir().unwrap();
            let user = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            std::fs::write(root.join("Chart.yaml"), "a: 1\n").unwrap();
            std::fs::write(root.join("other.toml"), other_rule).unwrap();
            if let Some(content) = discovered {
                std::fs::write(root.join(".ryl.toml"), content).unwrap();
            }
            let args = [config, &["--enable", enabled]].concat();
            let context = format!("{discovered:?} {args:?}");
            let (_, plain) = check(&root, user.path(), &args, &[]);
            assert!(!plain.contains(unavailable), "{context}: {plain}");
            let looked_up = [
                check(
                    &root,
                    user.path(),
                    &[&args[..], &["--schema-store"]].concat(),
                    &[],
                ),
                check(&root, user.path(), &args, &[("RYL_SCHEMA_STORE", "1")]),
            ];
            for (_, text) in looked_up {
                assert_eq!(text.matches(unavailable).count(), 1, "{context}: {text}");
            }
        }
    }
}

#[test]
fn disabling_the_schema_rule_after_loading_fetches_nothing() {
    let project = Project::new(&[(WORKFLOW, json!(false))]);
    let mut context = project.config(ENABLED).unwrap();
    context.config.disable_rules(&["schema"]);
    let file = ".github/workflows/ci.yml";
    assert_eq!(project.lint_with(&context, file, "a: 1\n"), [""; 0]);
    assert!(project.calls().is_empty());
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| {
            if path.is_dir() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}
