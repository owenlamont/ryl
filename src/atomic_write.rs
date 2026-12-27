use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn temp_file(path: &Path, private: bool) -> io::Result<(PathBuf, File)> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "write target has no file name")
    })?;
    let mut temp_name = OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(
        ".ryl-{}-{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = path.with_file_name(temp_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let file = options.open(&temp)?;
    Ok((temp, file))
}

pub(crate) fn write(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    write_with_metadata(path, bytes, replace, None)
}

/// Create `path`, readable only by this user, failing when it already exists.
pub(crate) fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    temp_file(path, true).and_then(|temp| write_temp(temp, path, bytes, false, None))
}

/// This process's user, read from a file it creates since `std` has no `geteuid`.
#[cfg(unix)]
pub(crate) fn new_file_owner(beside: &Path) -> io::Result<u32> {
    temp_file(beside, true).and_then(|(temp, file)| {
        let metadata = file.metadata();
        let _ = fs::remove_file(temp);
        metadata.map(|metadata| std::os::unix::fs::MetadataExt::uid(&metadata))
    })
}

pub(crate) fn copy_new(source: &Path, target: &Path) -> io::Result<()> {
    fs::read(source).and_then(|original| {
        fs::metadata(source).and_then(|metadata| {
            write_with_metadata(target, &original, false, Some(metadata))
        })
    })
}

fn write_with_metadata(
    path: &Path,
    bytes: &[u8],
    replace: bool,
    metadata: Option<fs::Metadata>,
) -> io::Result<()> {
    let metadata = if replace {
        fs::symlink_metadata(path).and_then(|source_metadata| {
            if source_metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing to follow a symlink",
                ));
            }
            OpenOptions::new()
                .write(true)
                .open(path)
                .map(|_| Some(source_metadata))
        })
    } else {
        Ok(metadata)
    };
    metadata.and_then(|metadata| {
        write_temp(temp_file(path, false)?, path, bytes, replace, metadata)
    })
}

fn write_temp(
    (temp, mut file): (PathBuf, File),
    path: &Path,
    bytes: &[u8],
    replace: bool,
    metadata: Option<fs::Metadata>,
) -> io::Result<()> {
    let temp = DropGuard::new(temp, |path| {
        let _ = fs::remove_file(path);
    });
    let written = metadata
        .map_or(Ok(()), |metadata| preserve_metadata(&file, &metadata))
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| file.sync_all());
    drop(file);
    written.and_then(|()| {
        if replace {
            fs::rename(temp.as_path(), path)
        } else {
            fs::hard_link(temp.as_path(), path)
        }
    })
}

fn preserve_metadata(file: &File, metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(unix)]
    let ownership = {
        use std::os::unix::fs::{MetadataExt, fchown};

        fchown(file, Some(metadata.uid()), Some(metadata.gid())).or(Err(
            io::Error::other("cannot preserve config owner and group"),
        ))
    };
    #[cfg(not(unix))]
    let ownership: io::Result<()> = Ok(());
    ownership.and_then(|()| file.set_permissions(metadata.permissions()))
}
