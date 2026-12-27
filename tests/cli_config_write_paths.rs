//! Where a config file's `[output]` and `cache-dir` settings may write.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

#[cfg(unix)]
use crate::common::cli::{make_pipe, run_with_deadline};
use crate::common::cli::{run, run_with_stdin, ryl};

const RULES: &str = "[lint.rules]\ntrailing-spaces = 'enable'\n";

struct Fixture {
    home: TempDir,
    project: PathBuf,
}

impl Fixture {
    fn new(settings: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().canonicalize().unwrap().join("project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("a.yaml"), "a: b\n").unwrap();
        fs::write(project.join(".ryl.toml"), format!("{settings}\n{RULES}")).unwrap();
        Self { home, project }
    }

    fn report(path: &str) -> Self {
        Self::new(&format!("[output.gitlab]\npath = '{path}'"))
    }

    fn outside(&self, name: &str) -> PathBuf {
        self.project.parent().unwrap().join(name)
    }

    fn ryl(&self, args: &[&str]) -> (i32, String, String) {
        run(ryl(self.home.path()).current_dir(&self.project).args(args))
    }

    fn refuses(&self, setting: &str, args: &[&str]) {
        let (code, _, stderr) = self.ryl(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(
            stderr.contains(&format!("invalid config: {setting}:")),
            "{args:?}: {stderr}"
        );
    }
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn paths_inside_the_config_folder_are_written() {
    let fixture = Fixture::new(
        "cache-dir = 'build/cache'\n[output.gitlab]\npath = 'reports/gl.json'",
    );
    fs::create_dir(fixture.project.join("reports")).unwrap();
    let report = fixture.project.join("reports/gl.json");
    for args in [
        &["check", "."][..],
        &["format", "--check", "."],
        &["check", "-c", ".ryl.toml", "."],
    ] {
        let (code, _, stderr) = fixture.ryl(args);
        assert_eq!(code, 0, "{args:?}: {stderr}");
        fs::remove_file(&report).unwrap();
    }
    assert!(fixture.project.join("build/cache").is_dir());
}

#[test]
fn reports_outside_the_config_folder_are_refused() {
    let absolute = std::env::temp_dir().join("ryl-outside.json");
    for path in [
        "../gl.json",
        "sub/../../gl.json",
        absolute.to_str().unwrap(),
    ] {
        let fixture = Fixture::report(path);
        for args in [
            &["check", "."][..],
            &["check", "--fix", "."],
            &["check", "-c", ".ryl.toml", "."],
            &["format", "--check", "."],
        ] {
            fixture.refuses("output.gitlab.path", args);
        }
        for args in [&["check", "-"][..], &["format", "--check", "-"]] {
            let (code, _, stderr) = run_with_stdin(
                ryl(fixture.home.path())
                    .current_dir(&fixture.project)
                    .args(args),
                b"a: b\n",
            );
            assert_eq!(code, 2, "{args:?}: {stderr}");
            assert!(stderr.contains("output.gitlab.path"), "{stderr}");
        }
        assert!(!fixture.outside("gl.json").exists());
        assert!(!absolute.exists());
    }
}

#[test]
fn a_report_path_resolves_against_the_current_directory() {
    let fixture = Fixture::report("gl.json");
    let report = fixture.outside("gl.json");
    let from_parent = |args: &[&str]| {
        run(ryl(fixture.home.path())
            .current_dir(report.parent().unwrap())
            .args(args))
    };
    for args in [
        &["check", "project"][..],
        &["check", "-c", "project/.ryl.toml", "project"],
    ] {
        let (code, _, stderr) = from_parent(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        let named = report.to_str().unwrap().trim_start_matches(r"\\?\");
        assert!(stderr.contains(named), "{stderr}");
        assert!(
            stderr.contains("--output-format gitlab --output-file PATH"),
            "{stderr}"
        );
        assert!(!report.exists());
    }
    let (code, _, stderr) = from_parent(&[
        "check",
        "--output-format",
        "gitlab",
        "--output-file",
        "gl.json",
        "project",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(report.exists());
}

#[test]
fn a_cache_outside_the_config_folder_is_refused() {
    let absolute = std::env::temp_dir().join("ryl-outside-cache");
    for path in ["../cache", absolute.to_str().unwrap()] {
        let fixture = Fixture::new(&format!("cache-dir = '{path}'"));
        fixture.refuses("cache-dir", &["check", "."]);
        fixture.refuses("cache-dir", &["format", "."]);
        assert!(!fixture.outside("cache").exists());
        assert!(!absolute.exists());
    }
}

#[test]
fn version_control_folders_are_refused() {
    for path in [
        ".git/hooks/x",
        ".GIT/x",
        "sub/.git/x",
        ".hg/x",
        ".svn/x",
        ".jj/x",
    ] {
        Fixture::report(path).refuses("output.gitlab.path", &["check", "."]);
        Fixture::new(&format!("cache-dir = '{path}'"))
            .refuses("cache-dir", &["check", "."]);
    }
}

#[test]
fn linked_folders_are_refused() {
    let fixture = Fixture::new(
        "cache-dir = 'link/cache'\n[output.gitlab]\npath = 'link/gl.json'",
    );
    let target = fixture.outside("target");
    fs::create_dir(&target).unwrap();
    link_dir(&target, &fixture.project.join("link"));
    fixture.refuses("output.gitlab.path", &["check", "."]);
    fixture.refuses("cache-dir", &["check", "--output-format", "standard", "."]);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_linked_report_file_is_refused() {
    let fixture = Fixture::report("gl.json");
    let victim = fixture.outside("victim");
    fs::write(&victim, "keep").unwrap();
    std::os::unix::fs::symlink(&victim, fixture.project.join("gl.json")).unwrap();
    fixture.refuses("output.gitlab.path", &["check", "."]);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}

#[cfg(unix)]
#[test]
fn another_name_for_a_version_control_folder_is_refused() {
    let fixture = Fixture::report("store/gl.json");
    fs::create_dir(fixture.project.join("store")).unwrap();
    link_dir(Path::new("store"), &fixture.project.join(".git"));
    fixture.refuses("output.gitlab.path", &["check", "."]);
    assert!(!fixture.project.join("store/gl.json").exists());
}

#[cfg(unix)]
fn check_with_pipe(name: &str) -> (i32, String) {
    let fixture =
        Fixture::new("cache-dir = 'cache'\n[output.gitlab]\npath = 'gl.json'");
    make_pipe(&fixture.project.join(name));
    let (code, _, stderr) = run_with_deadline(
        ryl(fixture.home.path())
            .current_dir(&fixture.project)
            .args(["check", "."]),
    );
    (code, stderr)
}

#[cfg(unix)]
#[test]
fn a_pipe_named_like_a_version_control_folder_is_not_opened() {
    for name in [".git", ".hg", ".svn", ".jj"] {
        let (code, stderr) = check_with_pipe(name);
        assert_eq!(code, 0, "{name}: {stderr}");
    }
}

#[cfg(unix)]
#[test]
fn a_pipe_at_a_path_the_config_writes_is_refused() {
    for (name, setting) in [("gl.json", "output.gitlab.path"), ("cache", "cache-dir")] {
        let (code, stderr) = check_with_pipe(name);
        assert_eq!(code, 2, "{name}: {stderr}");
        assert!(
            stderr.contains(&format!("invalid config: {setting}:")),
            "{stderr}"
        );
        assert!(stderr.contains("is not a regular file"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn an_absolute_path_may_spell_the_folder_without_its_links() {
    let fixture = Fixture::report("unused");
    let alias = fixture.outside("alias");
    link_dir(&fixture.project, &alias);
    let report = fixture.project.join("gl.json");
    let config = format!("[output.gitlab]\npath = '{}'\n{RULES}", report.display());
    fs::write(fixture.project.join(".ryl.toml"), config).unwrap();
    let (code, _, stderr) = run(ryl(fixture.home.path())
        .arg("check")
        .arg("--no-cache")
        .arg(alias.join("a.yaml")));
    assert_eq!(code, 0, "{stderr}");
    assert!(report.exists());
}

#[test]
fn command_line_paths_and_unused_settings_are_not_restricted() {
    let fixture =
        Fixture::new("cache-dir = '../cache'\n[output.gitlab]\npath = '../gl.json'");
    let (code, _, stderr) = fixture.ryl(&[
        "check",
        "--cache-dir",
        "../chosen",
        "--output-format",
        "gitlab",
        "--output-file",
        "../chosen.json",
        ".",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(fixture.outside("chosen").is_dir());
    assert!(fixture.outside("chosen.json").is_file());
    let (code, _, stderr) =
        fixture.ryl(&["check", "--no-cache", "--output-format", "standard", "."]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = fixture.ryl(&["check", "--diff", "."]);
    assert_eq!(code, 0, "{stderr}");
}

#[cfg(unix)]
#[test]
fn the_user_global_config_may_write_anywhere() {
    let fixture = Fixture::report("unused");
    fs::remove_file(fixture.project.join(".ryl.toml")).unwrap();
    let user = fixture.outside("user-config");
    fs::create_dir_all(user.join("ryl")).unwrap();
    let config = format!(
        "cache-dir = '{}'\n[output.gitlab]\npath = '{}'\n{RULES}",
        fixture.outside("cache").display(),
        fixture.outside("gl.json").display()
    );
    fs::write(user.join("ryl/ryl.toml"), config).unwrap();
    let (code, _, stderr) = run(ryl(fixture.home.path())
        .current_dir(&fixture.project)
        .env("XDG_CONFIG_HOME", &user)
        .args(["check", "."]));
    assert_eq!(code, 0, "{stderr}");
    assert!(fixture.outside("cache").is_dir());
    assert!(fixture.outside("gl.json").is_file());
}
