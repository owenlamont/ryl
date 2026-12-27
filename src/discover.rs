use std::ffi::OsStr;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
// Only the LSP's workspace pull needs this; gate it out of `--no-default-features` so
// it is not flagged dead.
#[cfg(feature = "lsp")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use ignore::{DirEntry, Error, WalkBuilder};

use crate::bounded_read::{is_special, read_regular};

pub fn is_yaml_path(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml")
    })
}

pub(crate) const VCS_DIRECTORIES: [&str; 4] = [".git", ".hg", ".svn", ".jj"];

/// The directory walk shared by the CLI and the LSP: git ignore/exclude, hidden files
/// included, no symlink follow, and VCS directories pruned. The walker never filters
/// its root, so a VCS directory named as an input is still walked.
///
/// The walker reads ignore files itself and without a limit, so a directory whose ignore
/// file is a device or pipe is not entered, and the walk ends with an `Unsupported` error.
pub fn walk_dir(dir: &Path) -> impl Iterator<Item = Result<DirEntry, Error>> + use<> {
    let special = Arc::new(OnceLock::new());
    if let Some(path) = dir
        .canonicalize()
        .ok()
        .and_then(|dir| dir.ancestors().find_map(special_ignore_file))
    {
        let _ = special.set(path);
    }
    let walk = special.get().is_none().then(|| {
        let special = Arc::clone(&special);
        WalkBuilder::new(dir)
            .hidden(false)
            .ignore(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .follow_links(false)
            .filter_entry(move |entry| {
                if !entry.file_type().is_some_and(|t| t.is_dir()) {
                    return true;
                }
                if VCS_DIRECTORIES.iter().any(|vcs| entry.file_name() == *vcs) {
                    return false;
                }
                special_ignore_file(entry.path())
                    .map(|path| special.set(path))
                    .is_none()
            })
            .build()
    });
    walk.into_iter().flatten().chain(
        std::iter::once_with(move || special.get().cloned())
            .flatten()
            .map(|path| {
                Err(Error::WithPath {
                    path,
                    err: Box::new(Error::Io(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "ignore file is not a regular file",
                    ))),
                })
            }),
    )
}

/// Longer than any path the system opens.
const MAX_GIT_LINE: usize = 64 * 1024;

fn special_ignore_file(dir: &Path) -> Option<PathBuf> {
    [".gitignore", ".ignore"]
        .into_iter()
        .map(|name| dir.join(name))
        .chain(git_exclude_files(&dir.join(".git")))
        .find(|path| is_special(path))
}

/// The files the `ignore` crate opens to find `info/exclude`, following a worktree's
/// `.git` file exactly as the crate does.
fn git_exclude_files(git: &Path) -> Vec<PathBuf> {
    if !git.is_file() {
        return vec![git.join("info/exclude")];
    }
    let private = first_line(git)
        .and_then(|line| line.strip_prefix("gitdir: ").map(PathBuf::from));
    private.map_or_else(Vec::new, |private| {
        let commondir = private.join("commondir");
        let exclude = first_line(&commondir).map(|line| {
            let common = if line.starts_with('.') {
                private.join(line)
            } else {
                PathBuf::from(line)
            };
            common.join("info/exclude")
        });
        std::iter::once(commondir).chain(exclude).collect()
    })
}

fn first_line(path: &Path) -> Option<String> {
    let bytes = read_regular(path, MAX_GIT_LINE).ok()?;
    bytes.lines().next()?.ok()
}

/// A regular file, or a symlink to one: `file_type` describes the link itself without
/// a `stat`, so only links pay for following.
#[must_use]
pub fn is_walked_file(entry: &DirEntry) -> bool {
    entry
        .file_type()
        .is_some_and(|t| t.is_file() || (t.is_symlink() && entry.path().is_file()))
}

/// The YAML files under `dir`, or `None` as soon as `cancel` is set (checked once per
/// entry), so a cancelled `workspace/diagnostic` stops enumerating a huge tree.
#[cfg(feature = "lsp")]
pub(crate) fn gather_yaml_from_dir_cancellable(
    dir: &Path,
    cancel: &AtomicBool,
) -> Option<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in walk_dir(dir).flatten() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if is_yaml_path(entry.path()) && is_walked_file(&entry) {
            files.push(entry.into_path());
        }
    }
    Some(files)
}
