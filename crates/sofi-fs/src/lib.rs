//! Shares filesystem operations between Sofi's build scripts and CLI.
//!
//! Use [`read_text_bytes`] for bounded inputs. Compare managed outputs with
//! [`compare_output`] or capture an [`OutputSnapshot`] with [`snapshot_output`]
//! before staging an edit with [`StagedFile::new_if_unchanged`].
//! [`absent_watch_path`] prepares a Cargo watch for an input that does not exist yet.
//!
//! Enable `packages` for temporary package directories and file replacement.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

mod output;
mod stage;
mod watch;

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub use output::{OutputStatus, compare_output, module_siblings, snapshot_output, unchanged};
pub use stage::{OutputSnapshot, StagedFile};
pub use std::fs::{DirEntry, File, Metadata};
pub use watch::absent_watch_path;

const MAX_TEXT_FILE_BYTES: u32 = 64 * 1024 * 1024;

/// Returns the error reported by oversized text probes.
///
/// # Examples
/// ```
/// assert_eq!(sofi_fs::text_file_too_large().kind(), std::io::ErrorKind::FileTooLarge);
/// ```
#[must_use]
pub fn text_file_too_large() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, "text file exceeds 64 MiB")
}

/// Reads a text input of at most 64 MiB without decoding it.
///
/// # Errors
/// Returns the underlying I/O error or [`io::ErrorKind::FileTooLarge`].
///
/// # Examples
/// ```
/// let bytes = sofi_fs::read_text_bytes(std::path::Path::new("Cargo.toml"))?;
/// assert!(!bytes.is_empty());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_text_bytes(path: &Path) -> io::Result<Vec<u8>> {
    read_file_bytes(File::open(path)?)
}

/// Reads an already opened text input with the same bound as [`read_text_bytes`].
///
/// # Errors
/// Returns the underlying I/O error or [`io::ErrorKind::FileTooLarge`].
///
/// # Examples
/// ```
/// let file = sofi_fs::open("Cargo.toml")?;
/// assert!(!sofi_fs::read_file_bytes(file)?.is_empty());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_file_bytes(file: File) -> io::Result<Vec<u8>> {
    // Metadata alone cannot enforce the limit for streams and growing files.
    if file.metadata().is_ok_and(|meta| meta.len() > u64::from(MAX_TEXT_FILE_BYTES)) {
        return Err(text_file_too_large());
    }
    bounded_bytes(file, MAX_TEXT_FILE_BYTES)
}

fn bounded_bytes(reader: impl Read, limit: u32) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(u64::from(limit) + 1);
    limited.read_to_end(&mut bytes)?;
    if limited.limit() == 0 {
        return Err(text_file_too_large());
    }
    Ok(bytes)
}

/// Filesystem adapter for [`std::path::absolute`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn absolute(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::path::absolute(path)
}

/// Filesystem adapter for [`fs::canonicalize`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// Filesystem adapter for [`fs::metadata`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    fs::metadata(path)
}

/// Filesystem adapter for [`fs::symlink_metadata`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    fs::symlink_metadata(path)
}

/// Filesystem adapter for [`fs::read_dir`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn read_dir(path: impl AsRef<Path>) -> io::Result<fs::ReadDir> {
    fs::read_dir(path)
}

/// Filesystem adapter for [`fs::read`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// Filesystem adapter for [`fs::create_dir_all`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir_all(path)
}

/// Filesystem adapter for [`fs::remove_file`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    fs::remove_file(path)
}

/// Filesystem adapter for [`File::open`].
/// # Errors
/// Propagates the underlying filesystem error.
pub fn open(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(path)
}

/// Probe [`Path::exists`], returning false on errors.
#[must_use]
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Probe [`Path::is_file`], returning false on errors.
#[must_use]
pub fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// Probe [`Path::is_dir`], returning false on errors.
#[must_use]
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// Probe [`Path::is_symlink`], returning false on errors.
#[must_use]
pub fn is_symlink(path: &Path) -> bool {
    path.is_symlink()
}

/// Rename a staged package into its final location.
/// # Errors
/// Propagates the filesystem rename error.
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    fs::rename(from, to)
}

#[cfg(feature = "packages")]
/// Write a replacement through a temporary file beside the destination.
/// # Errors
/// Returns an error if staging or persisting fails.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "output has no directory"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}

#[cfg(feature = "packages")]
/// Allocate a private staging directory on the destination filesystem.
/// # Errors
/// Returns an error if directory creation fails.
pub fn staging_dir(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(parent)
}

/// Modification time of an already open file, if available and after the epoch.
#[must_use]
pub fn modified_nanos(file: &File) -> Option<u128> {
    file.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
}

/// Query the type of an entry without following symlinks.
/// # Errors
/// Returns the filesystem error when the type cannot be determined.
pub fn file_type(entry: &DirEntry) -> io::Result<fs::FileType> {
    entry.file_type()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_text_stream_reads_only_one_extra_byte() {
        let mut bytes = &b"abcde"[..];
        assert_eq!(bounded_bytes(&mut bytes, 3).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        assert_eq!(bytes, b"e");
        assert_eq!(bounded_bytes(bytes, 1).unwrap(), b"e");
    }
}
