#![cfg(feature = "schema-network")]
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ryl::rules::schema::net::http::AgentFactory;
use ryl::self_update::{Error, GitHub, Install, Releases};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::common::cli::run;
use crate::schema_network::{TlsAgent, serve_tls};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TARGET: &str = if cfg!(windows) {
    "x86_64-pc-windows-msvc"
} else {
    "x86_64-unknown-linux-musl"
};
const ARCHIVE: &str = if cfg!(windows) {
    "ryl-x86_64-pc-windows-msvc.zip"
} else {
    "ryl-x86_64-unknown-linux-musl.tar.gz"
};
const EXE: &str = if cfg!(windows) { "ryl.exe" } else { "ryl" };

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A child another test forked during the write may briefly hold the file open for writing.
fn wait_until_runnable(exe: &Path) {
    let runnable = (0..500).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        Command::new(exe).arg("--version").output().is_ok()
    });
    assert!(runnable, "{} never became runnable", exe.display());
}

#[cfg(unix)]
fn write_binary(path: &Path, salt: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, format!("#!/bin/sh\necho ryl {VERSION}\n# {salt}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_runnable(path);
}

#[cfg(windows)]
fn write_binary(path: &Path, salt: &str) {
    let mut bytes = fs::read(env!("CARGO_BIN_EXE_ryl")).unwrap();
    bytes.extend(salt.as_bytes());
    fs::write(path, bytes).unwrap();
}

fn pack(salt: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    write_binary(&dir.path().join(EXE), salt);
    fs::write(dir.path().join("LICENSE"), salt).unwrap();
    let tar = if cfg!(windows) {
        "C:/Windows/System32/tar.exe"
    } else {
        "tar"
    };
    let archive = tempfile::tempdir().unwrap();
    let archive = archive.path().join(ARCHIVE);
    let status = Command::new(tar)
        .args(["-a", "-cf"])
        .arg(&archive)
        .arg("-C")
        .arg(dir.path())
        .args([EXE, "LICENSE"])
        .status()
        .unwrap();
    assert!(status.success());
    fs::read(archive).unwrap()
}

struct Published {
    tag: String,
    archive: Vec<u8>,
    sums: String,
    missing: &'static str,
    requests: RefCell<Vec<String>>,
}

impl Published {
    fn new(archive: Vec<u8>) -> Self {
        Self {
            tag: format!("v{VERSION}"),
            sums: format!("{}  {ARCHIVE}\n", sha256(&archive)),
            archive,
            missing: "",
            requests: RefCell::default(),
        }
    }
}

impl Releases for Published {
    fn latest_tag(&self) -> Result<String, Error> {
        self.requests.borrow_mut().push("latest".to_owned());
        Ok(self.tag.clone())
    }
    fn download(&self, tag: &str, name: &str) -> Result<Vec<u8>, Error> {
        self.requests.borrow_mut().push(format!("{tag}/{name}"));
        if name == self.missing {
            return Err(Error::Offline);
        }
        Ok(if name == "SHA256SUMS" {
            self.sums.clone().into_bytes()
        } else {
            self.archive.clone()
        })
    }
}

struct Sandbox {
    _dir: TempDir,
    install: Install,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let install = Install {
            exe: root.join("bin").join(EXE),
            data_dir: root.join("data"),
            tar: Install::current().tar,
        };
        fs::create_dir(root.join("bin")).unwrap();
        fs::create_dir(&install.data_dir).unwrap();
        write_binary(&install.exe, "installed");
        let sandbox = Self { _dir: dir, install };
        sandbox.write_receipt("1", &sandbox.install.exe, &sandbox.digest());
        sandbox
    }
    fn write_receipt(&self, version: &str, path: &Path, digest: &str) {
        fs::write(
            self.install.data_dir.join("receipt"),
            format!(
                "version={version}\npath={}\ntarget={TARGET}\nsha256={digest}\n",
                path.display()
            ),
        )
        .unwrap();
    }
    fn receipt(&self) -> String {
        fs::read_to_string(self.install.data_dir.join("receipt")).unwrap()
    }
    fn digest(&self) -> String {
        sha256(&fs::read(&self.install.exe).unwrap())
    }
    fn version(&self) -> String {
        run(Command::new(&self.install.exe).arg("--version")).1
    }
    fn bin_files(&self) -> Vec<PathBuf> {
        fs::read_dir(self.install.exe.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect()
    }
    fn assert_unchanged_after(&self, releases: &dyn Releases, expected: &str) {
        let before = (self.receipt(), self.digest());
        let error = self.install.update("0.0.1", releases).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!((self.receipt(), self.digest()), before);
        assert_eq!(self.version(), format!("ryl {VERSION}\n"));
        assert_eq!(self.bin_files(), std::slice::from_ref(&self.install.exe));
        assert!(!self.install.data_dir.join("update").exists());
    }
}

#[test]
fn successive_updates_replace_binary_receipt_and_notices() {
    let sandbox = Sandbox::new();
    for salt in ["first", "second"] {
        let previous = sandbox.digest();
        let releases = Published::new(pack(salt));
        let updated = sandbox.install.update("0.0.1", &releases).unwrap();
        assert_eq!(updated.as_deref(), Some(VERSION));
        assert_ne!(sandbox.digest(), previous);
        assert_eq!(
            sandbox.receipt(),
            format!(
                "version=1\npath={}\ntarget={TARGET}\nsha256={}\nsha256={previous}\n",
                sandbox.install.exe.display(),
                sandbox.digest()
            )
        );
        let notice = sandbox.install.data_dir.join("licenses/LICENSE");
        assert_eq!(fs::read_to_string(notice).unwrap(), salt);
        assert_eq!(
            *releases.requests.borrow(),
            [
                "latest".to_owned(),
                format!("v{VERSION}/SHA256SUMS"),
                format!("v{VERSION}/{ARCHIVE}")
            ]
        );
    }
    assert_eq!(sandbox.version(), format!("ryl {VERSION}\n"));
}

#[test]
fn receipt_path_may_spell_the_executable_differently() {
    let sandbox = Sandbox::new();
    let exe = &sandbox.install.exe;
    #[cfg(unix)]
    let recorded = {
        let alias = exe.parent().unwrap().with_file_name("alias");
        std::os::unix::fs::symlink(exe.parent().unwrap(), &alias).unwrap();
        alias.join(EXE)
    };
    #[cfg(windows)]
    let recorded = PathBuf::from(exe.to_str().unwrap().to_uppercase());
    assert_ne!(&recorded, exe);
    sandbox.write_receipt("1", &recorded, &sandbox.digest());
    let releases = Published::new(pack("new"));
    sandbox.install.update("0.0.1", &releases).unwrap();
    let path = format!("path={}", recorded.display());
    assert!(sandbox.receipt().lines().any(|line| line == path));
}

#[test]
fn hard_link_to_the_recorded_binary_is_refused() {
    let mut sandbox = Sandbox::new();
    let link = sandbox.install.data_dir.join(EXE);
    fs::hard_link(&sandbox.install.exe, &link).unwrap();
    sandbox.install.exe = link;
    let releases = Published::new(Vec::new());
    let error = sandbox.install.update("0.0.1", &releases).unwrap_err();
    assert!(matches!(error, Error::NotOwned { .. }), "{error}");
}

#[test]
fn equal_or_newer_versions_are_current() {
    let sandbox = Sandbox::new();
    for current in [VERSION, "999.0.0"] {
        let releases = Published::new(Vec::new());
        assert_eq!(sandbox.install.update(current, &releases).unwrap(), None);
        assert_eq!(*releases.requests.borrow(), ["latest"]);
    }
}

#[test]
fn run_reports_failures_with_their_causes() {
    let sandbox = Sandbox::new();
    let releases = Published::new(pack("new"));
    assert_eq!(sandbox.install.run("0.0.1", &releases), Ok(()));
    assert_eq!(sandbox.install.run(VERSION, &releases), Ok(()));
    let corrupt = Published::new(b"not an archive".to_vec());
    let error = sandbox.install.run("0.0.1", &corrupt).unwrap_err();
    assert!(error.contains("is unchanged: "), "{error}");
}

#[cfg(windows)]
#[test]
fn running_binary_is_replaced_and_its_backup_cleared_by_the_next_update() {
    let sandbox = Sandbox::new();
    let mut server = Command::new(&sandbox.install.exe)
        .arg("server")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let releases = Published::new(pack("first"));
    sandbox.install.update("0.0.1", &releases).unwrap();
    assert!(server.try_wait().unwrap().is_none());
    assert_eq!(sandbox.version(), format!("ryl {VERSION}\n"));
    server.kill().unwrap();
    server.wait().unwrap();
    let releases = Published::new(pack("second"));
    sandbox.install.update("0.0.1", &releases).unwrap();
    assert_eq!(sandbox.version(), format!("ryl {VERSION}\n"));
    assert_eq!(sandbox.bin_files().len(), 2);
}

#[test]
fn unmatched_receipts_are_refused_before_any_request() {
    let sandbox = Sandbox::new();
    let exe = &sandbox.install.exe;
    let digest = sandbox.digest();
    let releases = Published::new(Vec::new());
    for (version, path, digest) in [
        ("2", exe.as_path(), digest.as_str()),
        ("1", Path::new("elsewhere"), &digest),
        ("1", exe, "0000"),
    ] {
        sandbox.write_receipt(version, path, digest);
        sandbox.assert_unchanged_after(&releases, "was not installed by");
    }
    assert!(releases.requests.borrow().is_empty());
}

#[test]
fn refusals_name_the_package_manager() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let releases = Published::new(Vec::new());
    for (exe, marker, expected) in [
        ("uv/bin/ryl", "uv/uv-receipt.toml", "uv tool upgrade ryl"),
        ("pipx/bin/ryl", "pipx/pipx_metadata.json", "pipx upgrade"),
        (
            "venv/bin/ryl",
            "venv/lib/python3.15/site-packages/ryl-1.0.0.dist-info/INSTALLER",
            "python -m pip install --upgrade ryl",
        ),
        (
            "win/Scripts/ryl.exe",
            "win/Lib/site-packages/ryl-1.0.0.dist-info/INSTALLER",
            "python -m pip install --upgrade ryl",
        ),
        (
            "other/bin/ryl",
            "other/lib/python3.15/site-packages/ryl_other/INSTALLER",
            "the way it was installed",
        ),
        (
            "Packages/owenlamont.ryl_Source/ryl.exe",
            "Packages/marker",
            "winget upgrade --id owenlamont.ryl --exact",
        ),
        ("Cellar/ryl/1.0.0/bin/ryl", "Cellar/marker", "brew upgrade"),
        ("ryl", "marker", "the way it was installed"),
    ] {
        for file in [exe, marker] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "pip\n").unwrap();
        }
        let install = Install {
            exe: root.join(exe),
            data_dir: root.join("data"),
            tar: Install::current().tar,
        };
        let error = install.update("0.0.1", &releases).unwrap_err().to_string();
        assert!(error.contains(expected), "{exe}: {error}");
    }
    assert!(releases.requests.borrow().is_empty());
}

#[test]
fn unusable_downloads_keep_the_installed_binary() {
    let sandbox = Sandbox::new();
    let mut unlisted = Published::new(b"not an archive".to_vec());
    unlisted.sums = format!("{}  {ARCHIVE}\n", "0".repeat(64));
    sandbox.assert_unchanged_after(&unlisted, "SHA256SUMS does not match");

    let mut interrupted = Published::new(pack("new"));
    for missing in ["SHA256SUMS", ARCHIVE] {
        interrupted.missing = missing;
        sandbox.assert_unchanged_after(&interrupted, "needs the network");
    }

    let corrupt = Published::new(b"not an archive".to_vec());
    sandbox.assert_unchanged_after(&corrupt, "installed ryl is unchanged");

    let mut mislabelled = Published::new(pack("new"));
    mislabelled.tag = "v999.0.0".to_owned();
    sandbox.assert_unchanged_after(&mislabelled, "installed ryl is unchanged");

    let mut malformed = Published::new(Vec::new());
    for tag in ["1.0.0", "v1.0", "vnext"] {
        malformed.tag = tag.to_owned();
        sandbox.assert_unchanged_after(&malformed, "cannot tell the latest");
    }
}

#[test]
fn missing_tar_is_named() {
    let mut sandbox = Sandbox::new();
    sandbox.install.tar = "no-such-tar".into();
    let releases = Published::new(pack("new"));
    let error = sandbox.install.run("0.0.1", &releases).unwrap_err();
    assert!(error.contains("cannot run no-such-tar"), "{error}");
}

#[test]
fn receipt_without_a_target_is_refused_before_any_request() {
    let sandbox = Sandbox::new();
    let releases = Published::new(Vec::new());
    let receipt = sandbox.receipt();
    for target in ["", "target=\n"] {
        let edited = receipt.replace(&format!("target={TARGET}\n"), target);
        fs::write(sandbox.install.data_dir.join("receipt"), edited).unwrap();
        sandbox.assert_unchanged_after(&releases, "names no target");
    }
    assert!(releases.requests.borrow().is_empty());
}

#[cfg(unix)]
#[test]
fn unwritable_directories_are_named_before_any_download() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let releases = Published::new(Vec::new());
    let bin_dir = sandbox.install.exe.parent().unwrap();
    for dir in [&sandbox.install.data_dir, bin_dir] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
        let error = sandbox.install.update("0.0.1", &releases).unwrap_err();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        let expected = format!("cannot write to {}", dir.display());
        assert!(error.to_string().starts_with(&expected), "{error}");
    }
    assert_eq!(*releases.requests.borrow(), ["latest"]);
}

#[cfg(unix)]
#[test]
fn installed_mode_survives_an_update() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let exe = &sandbox.install.exe;
    fs::set_permissions(exe, fs::Permissions::from_mode(0o751)).unwrap();
    let releases = Published::new(pack("new"));
    sandbox.install.update("0.0.1", &releases).unwrap();
    let mode = fs::metadata(exe).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o751);
}

#[test]
fn update_recovers_after_an_interrupted_one() {
    let sandbox = Sandbox::new();
    let stage = sandbox.install.data_dir.join("update/ryl.d");
    fs::create_dir_all(&stage).unwrap();
    fs::write(stage.join("stale"), "").unwrap();
    let releases = Published::new(pack("new"));
    sandbox.install.update("0.0.1", &releases).unwrap();
    assert!(!sandbox.install.data_dir.join("licenses/stale").exists());
}

#[test]
fn concurrent_update_is_refused_before_any_request() {
    let sandbox = Sandbox::new();
    let lock = fs::File::create(sandbox.install.data_dir.join("lock")).unwrap();
    lock.lock().unwrap();
    let releases = Published::new(Vec::new());
    sandbox.assert_unchanged_after(&releases, "another update may be running");
    assert!(releases.requests.borrow().is_empty());
}

struct ReplacedMeanwhile<'a> {
    published: Published,
    exe: &'a Path,
}

impl Releases for ReplacedMeanwhile<'_> {
    fn latest_tag(&self) -> Result<String, Error> {
        self.published.latest_tag()
    }
    fn download(&self, tag: &str, name: &str) -> Result<Vec<u8>, Error> {
        write_binary(self.exe, "someone else's");
        self.published.download(tag, name)
    }
}

#[test]
fn binary_replaced_during_the_download_is_kept() {
    let sandbox = Sandbox::new();
    let releases = ReplacedMeanwhile {
        published: Published::new(pack("new")),
        exe: &sandbox.install.exe,
    };
    let error = sandbox.install.update("0.0.1", &releases).unwrap_err();
    assert!(matches!(error, Error::NotOwned { .. }), "{error}");
    assert!(
        fs::read(&sandbox.install.exe)
            .unwrap()
            .windows(14)
            .any(|part| part == b"someone else's")
    );
}

#[cfg(unix)]
#[test]
fn failed_replacement_keeps_the_installed_binary() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.install.data_dir.join("licenses"), "").unwrap();
    let releases = Published::new(pack("new"));
    sandbox.assert_unchanged_after(&releases, "cannot replace");
}

#[cfg(windows)]
#[test]
fn locked_binary_survives_and_updates_once_released() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let sandbox = Sandbox::new();
    let before = sandbox.digest();
    let lock = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&sandbox.install.exe)
        .unwrap();
    let releases = Published::new(pack("new"));
    let error = sandbox.install.update("0.0.1", &releases).unwrap_err();
    assert!(matches!(error, Error::Replace { .. }), "{error}");
    assert_eq!(sandbox.digest(), before);
    drop(lock);
    sandbox.install.update("0.0.1", &releases).unwrap();
    assert_ne!(sandbox.digest(), before);
}

struct GitHubAgent(TlsAgent);

impl AgentFactory for GitHubAgent {
    fn tls_config(&self) -> ureq::tls::TlsConfig {
        ureq::tls::TlsConfig::builder()
            .disable_verification(true)
            .build()
    }
    fn build(&self, config: ureq::config::Config) -> ureq::Agent {
        self.0.build(config)
    }
}

fn github(address: std::net::SocketAddr) -> GitHub {
    GitHub {
        factory: Box::new(GitHubAgent(TlsAgent(address))),
        offline: false,
        max_bytes: 4,
    }
}

#[test]
fn latest_tag_comes_from_the_release_redirect() {
    let redirect = b"HTTP/1.1 302 Found\r\nLocation: https://github.com/owenlamont/ryl/releases/tag/v1.2.3\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (tag, requests) =
        serve_tls(&[redirect], |address| github(address).latest_tag());
    assert_eq!(tag.unwrap(), "v1.2.3");
    assert!(requests[0].starts_with("GET /owenlamont/ryl/releases/latest "));

    let missing = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (tag, _) = serve_tls(&[missing], |address| github(address).latest_tag());
    assert!(matches!(tag, Err(Error::Latest(_))));
}

#[test]
fn downloads_follow_https_redirects_only() {
    let redirect = |to: &str| {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    };
    let body = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndata";
    let hop = redirect("https://assets.example.org/file");
    let (bytes, requests) = serve_tls(&[hop.as_bytes(), body], |address| {
        github(address).download("v1.2.3", "SHA256SUMS")
    });
    assert_eq!(bytes.unwrap(), b"data");
    assert!(
        requests[0]
            .starts_with("GET /owenlamont/ryl/releases/download/v1.2.3/SHA256SUMS ")
    );
    assert!(requests[1].contains("assets.example.org"));

    let plain = redirect("http://assets.example.org/file");
    let (refused, _) = serve_tls(&[plain.as_bytes()], |address| {
        github(address).download("v1.2.3", "SHA256SUMS")
    });
    let Err(Error::Download { source, .. }) = refused else {
        panic!("plain HTTP was followed");
    };
    assert!(
        matches!(*source, ureq::Error::RequireHttpsOnly(_)),
        "{source}"
    );

    let oversized =
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\ndata!";
    let truncated =
        b"HTTP/1.1 200 OK\r\nContent-Length: 40\r\nConnection: close\r\n\r\ndata";
    for response in [
        oversized.as_slice(),
        truncated,
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ] {
        let (bytes, _) = serve_tls(&[response], |address| {
            github(address).download("v1.2.3", "SHA256SUMS")
        });
        assert!(matches!(bytes, Err(Error::Download { .. })));
    }
}

fn copied_ryl(root: &Path) -> (PathBuf, Command) {
    let exe = root.join(EXE);
    fs::copy(env!("CARGO_BIN_EXE_ryl"), &exe).unwrap();
    wait_until_runnable(&exe);
    let mut command = Command::new(&exe);
    command
        .args(["self", "update"])
        .env("HOME", root)
        .env("LOCALAPPDATA", root.join("data"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("RYL_OFFLINE", "1");
    (exe, command)
}

#[test]
fn cli_refuses_an_extracted_binary() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut command) = copied_ryl(dir.path());
    for command in [
        &mut command,
        copied_ryl(dir.path()).1.env("XDG_DATA_HOME", ""),
    ] {
        let (code, stdout, stderr) = run(command);
        assert_eq!((code, stdout.as_str()), (2, ""));
        assert!(stderr.contains("was not installed by"), "{stderr}");
    }
}

#[test]
fn cli_reads_the_receipt_and_honours_offline() {
    let dir = tempfile::tempdir().unwrap();
    let (exe, mut command) = copied_ryl(dir.path());
    let data = dir.path().join("data/ryl/install");
    fs::create_dir_all(&data).unwrap();
    let digest = sha256(&fs::read(&exe).unwrap());
    fs::write(
        data.join("receipt"),
        format!(
            "version=1\npath={}\ntarget={TARGET}\nsha256={digest}\n",
            exe.display()
        ),
    )
    .unwrap();
    let (code, stdout, stderr) = run(&mut command);
    assert_eq!((code, stdout.as_str()), (2, ""));
    assert!(stderr.contains("RYL_OFFLINE is set"), "{stderr}");
}
