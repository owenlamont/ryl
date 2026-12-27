//! Reads for files a repository can choose: configs, schemas and cache entries.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

pub(crate) const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;

/// Whether `path` leads to a device, pipe or socket, whose contents may never end.
pub(crate) fn is_special(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| !metadata.is_file() && !metadata.is_dir())
}

fn read_prefix(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit as u64).read_to_end(&mut bytes))
        .map(|_| bytes)
}

/// The first `limit` bytes of `path`.
///
/// # Errors
/// Returns read failures, and refuses a device, pipe or socket.
pub fn read_regular(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    if is_special(path) {
        return Err(io::Error::other("not a regular file"));
    }
    read_prefix(path, limit)
}

fn within_config_limit(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("larger than the {MAX_CONFIG_BYTES} byte limit"),
        ));
    }
    Ok(bytes)
}

/// A config of any file kind, since the user may name a pipe.
pub(crate) fn read_config(path: &Path) -> io::Result<Vec<u8>> {
    read_prefix(path, MAX_CONFIG_BYTES + 1).and_then(within_config_limit)
}

pub(crate) fn read_regular_config_text(path: &Path) -> io::Result<String> {
    read_regular(path, MAX_CONFIG_BYTES + 1)
        .and_then(within_config_limit)
        .and_then(|bytes| {
            String::from_utf8(bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        })
}
