//! `ryl self update`: replaces a binary installed by `install.sh` or `install.ps1`.

use std::fs::{self, File};
use std::io;
use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::atomic_write;
use crate::rules::schema::net::http::{AgentFactory, StandardAgent, base_config};

const REPOSITORY: &str = "https://github.com/owenlamont/ryl";
const CONTENTS: &str = "ryl.d";
const BINARY: &str = if cfg!(windows) { "ryl.exe" } else { "ryl" };
const ARCHIVE_EXTENSION: &str = if cfg!(windows) { "zip" } else { "tar.gz" };
const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "{exe} was not installed by ryl's install script, or has changed since; {hint}"
    )]
    NotOwned { exe: String, hint: &'static str },
    #[error("the install receipt {0} names no target; run the install script again")]
    NoTarget(String),
    #[error("cannot lock {path}; another update may be running")]
    Lock {
        path: String,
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
    #[error("cannot write to {path}")]
    Write {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("cannot unpack {archive}; the installed ryl is unchanged")]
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
    pub factory: Box<dyn AgentFactory>,
    pub offline: bool,
    pub max_bytes: u64,
}

impl GitHub {
    #[must_use]
    pub fn new(offline: bool) -> Self {
        Self {
            factory: Box::new(StandardAgent),
            offline,
            max_bytes: MAX_ARCHIVE_BYTES,
        }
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
            .limit(self.max_bytes)
            .read_to_vec()
            .map_err(|source| download_error(&url, source))
    }
}

/// An executable and the directory where the install scripts keep its receipt.
pub struct Install {
    pub exe: PathBuf,
    pub data_dir: PathBuf,
    pub tar: PathBuf,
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
            tar: tar_program(),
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
        if !(same_path && has("version=1") && has(&format!("sha256={digest}"))) {
            return Err(Error::NotOwned {
                exe: displayed(&self.exe),
                hint: upgrade_hint(&self.exe),
            });
        }
        let target = field("target=")
            .filter(|target| !target.is_empty())
            .ok_or_else(|| Error::NoTarget(displayed(&self.receipt())))?;
        Ok(Owned {
            path: path.to_owned(),
            target: target.to_owned(),
            digest,
        })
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
        let lock_path = self.data_dir.join("lock");
        let lock = File::create(&lock_path).map_err(|source| Error::Write {
            path: displayed(&lock_path),
            source,
        })?;
        lock.try_lock().map_err(|source| Error::Lock {
            path: displayed(&lock_path),
            source: source.into(),
        })?;
        // Closing the file is not enough: a child forked meanwhile still holds the lock.
        let _lock = DropGuard::new(lock, |file| {
            let _ = file.unlock();
        });

        let tag = releases.latest_tag()?;
        let latest = tag.strip_prefix('v').unwrap_or_default();
        let parsed = parse_version(latest).ok_or_else(|| Error::Latest(tag.clone()))?;
        if parse_version(current) >= Some(parsed) {
            return Ok(None);
        }

        let stage = self.data_dir.join("update");
        let binary_stage = self.exe.with_file_name(".ryl-update");
        let clear = |stages: &[PathBuf; 2]| {
            for stage in stages {
                let _ = fs::remove_dir_all(stage);
            }
        };
        let stages = [stage, binary_stage];
        clear(&stages);
        let stages = DropGuard::new(stages, |stages| clear(&stages));
        for stage in &*stages {
            fs::create_dir(stage).map_err(|source| Error::Write {
                path: displayed(stage),
                source,
            })?;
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

        let [stage, binary_stage] = &*stages;
        let notices = stage.join(CONTENTS);
        let binary = binary_stage.join(CONTENTS).join(BINARY);
        let digest = self
            .extract(&bytes, stage, None)
            .and_then(|()| fs::remove_file(notices.join(BINARY)))
            .and_then(|()| self.extract(&bytes, binary_stage, Some(BINARY)))
            .and_then(|()| self.settle(&binary))
            .and_then(|()| check_version(&binary, latest))
            .and_then(|()| fs::read(&binary))
            .map(|bytes| sha256(&bytes))
            .map_err(|source| Error::Unpack { archive, source })?;

        // Listing both digests keeps the receipt valid on either side of the swap.
        let receipt = format!(
            "version=1\npath={path}\ntarget={target}\nsha256={digest}\nsha256={}\n",
            self.owned()?.digest,
        );
        let licenses = self.data_dir.join("licenses");
        let _ = fs::remove_dir_all(&licenses);
        fs::rename(notices, licenses)
            .and_then(|()| {
                atomic_write::write(&self.receipt(), receipt.as_bytes(), true)
            })
            .and_then(|()| replace(&binary, &self.exe))
            .map_err(|source| Error::Replace {
                exe: displayed(&self.exe),
                source,
            })?;
        Ok(Some(latest.to_owned()))
    }

    /// Keeps the installed mode, whatever the umask, and flushes `binary` to disk.
    fn settle(&self, binary: &Path) -> io::Result<()> {
        fs::metadata(&self.exe)
            .and_then(|installed| fs::set_permissions(binary, installed.permissions()))
            .and_then(|()| File::options().read(true).write(cfg!(windows)).open(binary))
            .and_then(|file| file.sync_all())
    }

    /// Leaves the new binary for `tar` to write: a file this process held open for writing can
    /// stay open in a child another thread forks, and Linux refuses to run it meanwhile.
    fn extract(
        &self,
        archive: &[u8],
        stage: &Path,
        member: Option<&str>,
    ) -> io::Result<()> {
        let contents = stage.join(CONTENTS);
        fs::write(stage.join("archive"), archive)
            .and_then(|()| fs::create_dir(&contents))
            .and_then(|()| {
                Command::new(&self.tar)
                    .args(["-xzof", "../archive"])
                    .args(member)
                    .current_dir(&contents)
                    .output()
                    .map_err(|error| {
                        let tar = displayed(&self.tar);
                        io::Error::new(
                            error.kind(),
                            format!("cannot run {tar}: {error}"),
                        )
                    })
            })
            .and_then(|output| {
                let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                output
                    .status
                    .success()
                    .then_some(())
                    .ok_or_else(|| io::Error::other(stderr))
            })
    }
}

fn check_version(binary: &Path, version: &str) -> io::Result<()> {
    Command::new(binary)
        .arg("--version")
        .output()
        .and_then(|output| {
            let reported = String::from_utf8_lossy(&output.stdout);
            (reported.trim() == format!("ryl {version}"))
                .then_some(())
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "expected ryl {version}, but the binary reports {reported:?}"
                    ))
                })
        })
}

/// Drops the verbatim prefix Windows puts on a canonical path.
fn displayed(path: &Path) -> String {
    let path = path.display().to_string();
    path.trim_start_matches(r"\\?\").to_owned()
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
