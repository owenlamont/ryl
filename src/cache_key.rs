//! The per-user key behind result cache entry names, so only this user's runs can name one.

use std::path::Path;
use std::{fs, io};

use crate::atomic_write;
use crate::bounded_read::read_regular;
use crate::cli_support::lexical_abspath;
use crate::discover::VCS_DIRECTORIES;

const KEY_BYTES: usize = 32;

/// The key, created on first use, or `None` when it cannot be kept outside the project.
#[must_use]
pub fn load(cwd: &Path) -> Option<[u8; KEY_BYTES]> {
    dirs_next::cache_dir()
        .map(|dir| lexical_abspath(&dir.join("ryl")))
        .filter(|dir| !in_project(dir, cwd) && fs::create_dir_all(dir).is_ok())
        .and_then(|dir| dir.canonicalize().ok())
        .filter(|dir| cwd.canonicalize().is_ok_and(|cwd| !in_project(dir, &cwd)))
        .map(|dir| dir.join("result-cache-key"))
        .and_then(|path| read(&path).or_else(|| create(&path)))
}

/// A parallel run may store a key first, so the stored one is what counts.
fn create(path: &Path) -> Option<[u8; KEY_BYTES]> {
    let mut key = [0; KEY_BYTES];
    let _ = getrandom::fill(&mut key)
        .map_err(io::Error::other)
        .and_then(|()| atomic_write::create_private(path, &key));
    read(path)
}

fn read(path: &Path) -> Option<[u8; KEY_BYTES]> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.is_file() && is_private(path, metadata))
        .and_then(|_| read_regular(path, KEY_BYTES + 1).ok())
        .and_then(|bytes| bytes.try_into().ok())
}

#[cfg(unix)]
fn is_private(path: &Path, metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    metadata.mode() & 0o777 == 0o600
        && atomic_write::new_file_owner(path).is_ok_and(|uid| uid == metadata.uid())
}

#[cfg(not(unix))]
fn is_private(_: &Path, _: &fs::Metadata) -> bool {
    true
}

/// Whether `dir` is under `cwd` or in a checkout, where a repository could supply the key.
fn in_project(dir: &Path, cwd: &Path) -> bool {
    dir.starts_with(cwd)
        || dir.ancestors().any(|ancestor| {
            VCS_DIRECTORIES
                .iter()
                .any(|vcs| ancestor.join(vcs).exists())
        })
}
