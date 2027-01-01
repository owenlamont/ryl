//! One user config serves every folder that has no project config, and its relative paths
//! start at the folder of each file.

use std::fs;
use std::path::Path;

use tempfile::{TempDir, tempdir};

use crate::common::cli::{run, ryl};

/// Each file holds one `colons` finding.
fn project(config: &str, files: &[&str]) -> TempDir {
    let dir = tempdir().unwrap();
    for (path, content) in (files.iter().map(|file| (*file, "a:  b\n")))
        .chain([("home/user/ryl/ryl.toml", config)])
    {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    dir
}

fn check(dir: &Path, inputs: &[&str]) -> (i32, String) {
    let home = dir.join("home");
    let (code, stdout, stderr) = run(ryl(&home)
        .current_dir(home.join("p"))
        .env("XDG_CONFIG_HOME", home.join("user"))
        .args(["check", "--no-cache", "--output-format", "parsable"])
        .args(inputs));
    (code, stdout + &stderr)
}

fn flagged(dir: &Path, inputs: &[&str]) -> Vec<String> {
    let (_, text) = check(dir, inputs);
    let mut files: Vec<_> = (text.lines())
        .map(|line| {
            assert!(line.contains("(colons)"), "{text}");
            let file = line.split(".yaml").next().unwrap();
            let file = file.replace('\\', "/");
            file.trim_start_matches("./").to_owned()
        })
        .collect();
    files.sort();
    files
}

const FILES: [&str; 10] = [
    "home/p/a.yaml",
    "home/p/b.yaml",
    "home/p/sub/a.yaml",
    "home/p/sub/b.yaml",
    "home/p/sub/c.yaml",
    "home/p/sub/deep/a.yaml",
    "home/p/sub/deep/c.yaml",
    "home/p/sub/deep/d.yaml",
    "home/other/a.yaml",
    "home/other/d.yaml",
];

#[test]
fn relative_patterns_start_at_the_folder_of_each_file() {
    let dir = project(
        "exclude = ['/a.yaml', 'sub/b.yaml']\n\
         [files]\nyaml = ['/*.yaml']\n\
         [lint.rules]\ncolons = 'enable'\n\
         [lint.per-file-ignores]\n'./c.yaml' = ['colons']\n'sub/d.yaml' = ['colons']\n",
        &FILES,
    );
    assert_eq!(
        flagged(dir.path(), &[".", "../other"]),
        ["../other/d", "b", "sub/b", "sub/deep/d"]
    );
}

#[test]
fn a_glob_leading_out_of_the_folder_depends_on_the_folder() {
    let dir = project(
        "[lint.rules]\ncolons = 'enable'\n\
         [lint.per-file-ignores]\n'../deep/*.yaml' = ['colons']\n",
        &FILES,
    );
    assert_eq!(
        flagged(dir.path(), &["sub", "../other"]),
        ["../other/a", "../other/d", "sub/a", "sub/b", "sub/c"]
    );
}

#[test]
fn an_absolute_glob_selects_the_same_files_from_every_folder() {
    let dir = project("", &FILES);
    let root = dir.path().canonicalize().unwrap().display().to_string();
    let root = root.trim_start_matches(r"\\?\").replace('\\', "/");
    fs::write(
        Path::new(&root).join("home/user/ryl/ryl.toml"),
        format!(
            "[lint.rules]\ncolons = 'enable'\n\
             [lint.per-file-ignores]\n'{root}/home/p/sub/*' = ['colons']\n"
        ),
    )
    .unwrap();
    assert_eq!(flagged(Path::new(&root), &["."]), ["a", "b"]);
}

#[test]
fn a_file_named_by_a_relative_path_is_read_from_each_folder() {
    let dir = project(
        "exclude-from-file = 'skip'\n[lint.rules]\ncolons = 'enable'\n",
        &FILES,
    );
    let home = dir.path().join("home");
    for (folder, pattern) in [
        ("p", "# none"),
        ("p/sub", "a.yaml"),
        ("p/sub/deep", "c.yaml"),
    ] {
        fs::write(home.join(folder).join("skip"), pattern).unwrap();
    }
    assert_eq!(
        flagged(dir.path(), &["sub"]),
        ["sub/b", "sub/c", "sub/deep/a", "sub/deep/d"]
    );
    let (code, text) = check(dir.path(), &["--enable", "sequence-ordering", "sub"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("orders"), "{text}");

    fs::remove_file(home.join("p/sub/skip")).unwrap();
    let (code, text) = check(dir.path(), &["sub"]);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("failed to read exclude-from-file sub"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn a_folder_may_have_any_name() {
    let dir = project(
        "exclude-from-file = 'skip'\n[lint.rules]\ncolons = 'enable'\n",
        &["home/p/<any folder>/a.yaml", "home/p/other/a.yaml"],
    );
    let folder = dir.path().join("home/p");
    fs::write(folder.join("<any folder>/skip"), "/a.yaml\n").unwrap();
    fs::write(folder.join("other/skip"), "/b.yaml\n").unwrap();
    fs::write(folder.join("skip"), "").unwrap();
    assert_eq!(
        flagged(dir.path(), &["<any folder>/a.yaml", "other/a.yaml"]),
        ["other/a"]
    );
}

#[test]
fn an_extended_config_is_read_from_each_folder_first() {
    let dir = project("", &FILES);
    let home = dir.path().join("home");
    fs::remove_file(home.join("user/ryl/ryl.toml")).unwrap();
    fs::create_dir(home.join("user/yamllint")).unwrap();
    for (path, content) in [
        ("user/yamllint/config", "extends: base\n"),
        ("p/base", "rules: {colons: enable}\n"),
        ("p/sub/base", "rules: {colons: disable, anchors: enable}\n"),
    ] {
        fs::write(home.join(path), content).unwrap();
    }
    let args = ["--no-warnings", "a.yaml", "sub/a.yaml", "sub/deep/a.yaml"];
    assert_eq!(flagged(dir.path(), &args), ["a", "sub/deep/a"]);
}

#[test]
fn a_broken_config_is_reported() {
    let dir = project("[lint.rules]\nnone = 'enable'\n", &FILES);
    let (code, text) = check(dir.path(), &["."]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("none"), "{text}");
}

#[test]
fn a_relative_cache_dir_is_made_in_each_folder() {
    let dir = project(
        "cache-dir = 'kept'\n[lint.rules]\ncolons = 'enable'\n",
        &["home/p/a.yaml", "home/p/sub/a.yaml"],
    );
    let home = dir.path().join("home");
    let (code, _, stderr) = run(ryl(&home)
        .current_dir(home.join("p"))
        .env("XDG_CONFIG_HOME", home.join("user"))
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .args(["check", "."]));
    assert_eq!(code, 1, "{stderr}");
    for folder in ["p", "p/sub"] {
        assert!(home.join(folder).join("kept").is_dir(), "{folder}");
    }
}
