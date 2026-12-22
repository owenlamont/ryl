//! `ryl self update`: replaces a binary installed by `install.sh` or `install.ps1`.

use std::fs::{self, File};
use std::io;
use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::atomic_write;
use crate::rules::schema::net::http::{AgentFactory, StandardAgent, base_config};

const REPOSITORY: &str = "https://github.com/owenlamont/ryl";
const ARCHIVE_EXTENSION: &str = if cfg!(windows) { "zip" } else { "tar.gz" };
const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "{exe} was not installed by ryl's install script, or has changed since; {hint}"
    )]
    NotOwned { exe: String, hint: &'static str },
    #[error("cannot lock the install receipt; another update may be running")]
    Lock {
        #[source]
        source: io::Error,
    },
    #[error("ryl self update needs the network, but RYL_OFFLINE is set")]
    Offline,
    #[error("cannot download {url}")]
    Download {
        url: String,
        #[source]
        source: Box<ureq::Error>,
    },
    #[error("cannot tell the latest ryl release from {0:?}")]
    Latest(String),
    #[error("SHA256SUMS does not match the downloaded {0}")]
    Checksum(String),
    #[error("cannot use the downloaded {archive}; the installed ryl is unchanged")]
    Unpack {
        archive: String,
        #[source]
        source: io::Error,
    },
    #[error("cannot replace {exe}")]
    Replace {
        exe: String,
        #[source]
        source: io::Error,
    },
}

pub trait Releases {
    /// # Errors
    /// Returns transport failures.
    fn latest_tag(&self) -> Result<String, Error>;
    /// # Errors
    /// Returns transport failures.
    fn download(&self, tag: &str, name: &str) -> Result<Vec<u8>, Error>;
}

pub struct GitHub {
    factory: Box<dyn AgentFactory>,
    offline: bool,
}

impl GitHub {
    #[must_use]
    pub fn new(offline: bool) -> Self {
        Self::with_factory(Box::new(StandardAgent), offline)
    }

    #[must_use]
    pub fn with_factory(factory: Box<dyn AgentFactory>, offline: bool) -> Self {
        Self { factory, offline }
    }

    fn get(
        &self,
        url: &str,
        max_redirects: u32,
    ) -> Result<ureq::http::Response<ureq::Body>, Error> {
        if self.offline {
            return Err(Error::Offline);
        }
        let config = base_config(self.factory.as_ref(), Duration::from_mins(5))
            .https_only(true)
            .max_redirects(max_redirects)
            .build();
        self.factory
            .build(config)
            .get(url)
            .call()
            .map_err(|source| download_error(url, source))
    }
}

fn download_error(url: &str, source: ureq::Error) -> Error {
    Error::Download {
        url: url.to_owned(),
        source: Box::new(source),
    }
}

impl Releases for GitHub {
    fn latest_tag(&self) -> Result<String, Error> {
        let response = self.get(&format!("{REPOSITORY}/releases/latest"), 0)?;
        let location = response.headers().get("Location").map_or_default(|value| {
            String::from_utf8_lossy(value.as_bytes()).into_owned()
        });
        location
            .strip_prefix(&format!("{REPOSITORY}/releases/tag/"))
            .map(str::to_owned)
            .ok_or(Error::Latest(location.clone()))
    }

    fn download(&self, tag: &str, name: &str) -> Result<Vec<u8>, Error> {
        eprintln!("Downloading {name} {tag}");
        let url = format!("{REPOSITORY}/releases/download/{tag}/{name}");
        self.get(&url, 5)?
            .body_mut()
            .with_config()
            .limit(MAX_ARCHIVE_BYTES)
            .read_to_vec()
            .map_err(|source| download_error(&url, source))
    }
}

/// An executable and the directory where the install scripts keep its receipt.
pub struct Install {
    pub exe: PathBuf,
    pub data_dir: PathBuf,
}

struct Owned {
    path: String,
    target: String,
    digest: String,
}

impl Install {
    #[must_use]
    pub fn current() -> Self {
        Self {
            exe: std::env::current_exe()
                .and_then(|exe| exe.canonicalize())
                .unwrap_or_default(),
            data_dir: data_home().unwrap_or_default().join("ryl/install"),
        }
    }

    fn owned(&self) -> Result<Owned, Error> {
        let receipt = fs::read_to_string(self.receipt()).unwrap_or_default();
        let has = |expected: &str| receipt.lines().any(|line| line == expected);
        let field = |key| receipt.lines().find_map(|line| line.strip_prefix(key));
        let digest = sha256(&fs::read(&self.exe).unwrap_or_default());
        let path = field("path=").unwrap_or_default();
        let same_path = self.exe.canonicalize().is_ok_and(|exe| {
            Path::new(path)
                .canonicalize()
                .is_ok_and(|recorded| recorded == exe)
        });
        if same_path && has("version=1") && has(&format!("sha256={digest}")) {
            Ok(Owned {
                path: path.to_owned(),
                target: field("target=").unwrap_or_default().to_owned(),
                digest,
            })
        } else {
            Err(Error::NotOwned {
                exe: self.displayed_exe(),
                hint: upgrade_hint(&self.exe),
            })
        }
    }

    /// Drops the verbatim prefix Windows puts on a canonical path.
    fn displayed_exe(&self) -> String {
        let exe = self.exe.display().to_string();
        exe.trim_start_matches(r"\\?\").to_owned()
    }

    fn receipt(&self) -> PathBuf {
        self.data_dir.join("receipt")
    }

    /// Runs [`Self::update`] and prints the outcome.
    ///
    /// # Errors
    /// Returns the failure and its causes as one message.
    pub fn run(&self, current: &str, releases: &dyn Releases) -> Result<(), String> {
        let updated = self.update(current, releases).map_err(|error| {
            let causes = std::iter::successors(
                Some(&error as &dyn std::error::Error),
                |cause| cause.source(),
            );
            let causes: Vec<_> = causes.map(ToString::to_string).collect();
            format!("error: {}", causes.join(": "))
        })?;
        match updated {
            Some(latest) => println!("Updated ryl {current} to {latest}"),
            None => println!("ryl {current} is up to date"),
        }
        Ok(())
    }

    /// Updates to the latest release, returning its version, or `None` when `current` is
    /// already as new.
    ///
    /// # Errors
    /// Refuses an executable the install receipt does not match, before any request, and
    /// returns download, verification and filesystem failures with a working binary in place.
    pub fn update(
        &self,
        current: &str,
        releases: &dyn Releases,
    ) -> Result<Option<String>, Error> {
        let Owned { path, target, .. } = self.owned()?;
        let _lock = File::create(self.data_dir.join("lock"))
            .and_then(|file| file.try_lock().map(|()| file).map_err(io::Error::from))
            .map_err(|source| Error::Lock { source })?;

        let tag = releases.latest_tag()?;
        let latest = tag.strip_prefix('v').unwrap_or_default();
        let parsed = parse_version(latest).ok_or_else(|| Error::Latest(tag.clone()))?;
        if parse_version(current) >= Some(parsed) {
            return Ok(None);
        }

        let archive = format!("ryl-{target}.{ARCHIVE_EXTENSION}");
        let sums = releases.download(&tag, "SHA256SUMS")?;
        let bytes = releases.download(&tag, &archive)?;
        let expected = format!("{}  {archive}", sha256(&bytes));
        if !String::from_utf8_lossy(&sums)
            .lines()
            .any(|line| line == expected)
        {
            return Err(Error::Checksum(archive));
        }

        let stage = self.data_dir.join("update");
        let binary = self
            .exe
            .with_file_name(format!(".ryl-update{}", std::env::consts::EXE_SUFFIX));
        let _ = fs::remove_dir_all(&stage);
        let paths = DropGuard::new((stage, binary), |(stage, binary)| {
            let _ = fs::remove_dir_all(stage);
            let _ = fs::remove_file(binary);
        });
        let (stage, binary) = &*paths;
        let digest = unpack(&bytes, latest, stage, binary)
            .map_err(|source| Error::Unpack { archive, source })?;

        // Listing both digests keeps the receipt valid on either side of the swap.
        let receipt = format!(
            "version=1\npath={path}\ntarget={target}\nsha256={digest}\nsha256={}\n",
            self.owned()?.digest,
        );
        let licenses = self.data_dir.join("licenses");
        let _ = fs::remove_dir_all(&licenses);
        fs::rename(stage.join("ryl.d"), licenses)
            .and_then(|()| {
                atomic_write::write(&self.receipt(), receipt.as_bytes(), true)
            })
            .and_then(|()| replace(binary, &self.exe))
            .map_err(|source| Error::Replace {
                exe: self.displayed_exe(),
                source,
            })?;
        Ok(Some(latest.to_owned()))
    }
}

/// Leaves a runnable `binary` beside the installed one and the notices in `stage/ryl.d`,
/// returning the binary's digest.
fn unpack(
    archive: &[u8],
    version: &str,
    stage: &Path,
    binary: &Path,
) -> io::Result<String> {
    let contents = stage.join("ryl.d");
    let extracted = contents.join(format!("ryl{}", std::env::consts::EXE_SUFFIX));
    fs::create_dir_all(&contents)
        .and_then(|()| fs::write(stage.join("archive"), archive))
        .and_then(|()| {
            Command::new(tar_program())
                .args(["-xzof", "../archive"])
                .current_dir(&contents)
                .output()
        })
        .and_then(|output| succeeded(&output, |_| true))
        .and_then(|()| fs::copy(&extracted, binary))
        .and_then(|_| fs::remove_file(&extracted))
        .and_then(|()| File::options().write(true).open(binary))
        .and_then(|file| file.sync_all())
        .and_then(|()| Command::new(binary).arg("--version").output())
        .and_then(|output| {
            succeeded(&output, |stdout| stdout.trim() == format!("ryl {version}"))
        })
        .and_then(|()| fs::read(binary))
        .map(|bytes| sha256(&bytes))
}

fn succeeded(output: &Output, expected: impl Fn(&str) -> bool) -> io::Result<()> {
    if output.status.success() && expected(&String::from_utf8_lossy(&output.stdout)) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )))
    }
}

#[cfg(not(windows))]
fn tar_program() -> PathBuf {
    "tar".into()
}

/// Windows ships bsdtar, which reads zip; a `tar` on `PATH` may be GNU tar, which cannot.
#[cfg(windows)]
fn tar_program() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default())
        .join("System32/tar.exe")
}

#[cfg(not(windows))]
fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
}

#[cfg(windows)]
fn data_home() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

#[cfg(not(windows))]
fn replace(new: &Path, exe: &Path) -> io::Result<()> {
    fs::rename(new, exe)
}

/// Windows refuses to overwrite a running executable but lets it be renamed; the old one stays
/// locked until its last process exits, so a later update removes it.
#[cfg(windows)]
fn replace(new: &Path, exe: &Path) -> io::Result<()> {
    let dir = exe.parent().expect("an executable has a parent directory");
    for entry in fs::read_dir(dir)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(".ryl-old-") {
            let _ = fs::remove_file(entry.path());
        }
    }
    let old = dir.join(format!(".ryl-old-{}", std::process::id()));
    fs::rename(exe, &old)?;
    fs::rename(new, exe).inspect_err(|_| {
        let _ = fs::rename(&old, exe);
    })
}

fn sha256(bytes: &[u8]) -> String {
    crate::report::hex_digest(&Sha256::digest(bytes))
}

fn parse_version(text: &str) -> Option<[u64; 3]> {
    text.split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<_>>>()
        .and_then(|parts| parts.try_into().ok())
}

fn upgrade_hint(exe: &Path) -> &'static str {
    let prefix = exe.ancestors().nth(2).unwrap_or(exe);
    let under = |name: &str| {
        exe.components()
            .any(|part| part.as_os_str().to_string_lossy().starts_with(name))
    };
    if prefix.join("uv-receipt.toml").exists() {
        "run `uv tool upgrade ryl` instead"
    } else if prefix.join("pipx_metadata.json").exists() {
        "run `pipx upgrade ryl` instead"
    } else if pip_installed(prefix) {
        "run `python -m pip install --upgrade ryl` in its Python environment instead"
    } else if under("owenlamont.ryl_") {
        "run `winget upgrade --id owenlamont.ryl --exact` instead"
    } else if under("Cellar") {
        "run `brew upgrade ryl` instead"
    } else {
        "upgrade it the way it was installed"
    }
}

fn pip_installed(prefix: &Path) -> bool {
    let entries = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten();
    entries(prefix.join("lib"))
        .map(|python| python.path())
        .chain([prefix.join("Lib"), prefix.to_owned()])
        .flat_map(|lib| entries(lib.join("site-packages")))
        .filter(|package| {
            let name = package.file_name();
            let name = name.to_string_lossy();
            name.starts_with("ryl-") && name.ends_with(".dist-info")
        })
        .any(|package| {
            fs::read_to_string(package.path().join("INSTALLER"))
                .is_ok_and(|installer| installer.trim() == "pip")
        })
}
