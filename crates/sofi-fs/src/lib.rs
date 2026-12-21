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

#[cfg(feature = "packages")]
use std::io::Write as _;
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
    read_bounded_bytes(file, MAX_TEXT_FILE_BYTES)
}

fn read_bounded_bytes(reader: impl Read, max_bytes: u32) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(u64::from(max_bytes) + 1);
    limited.read_to_end(&mut bytes)?;
    if limited.limit() == 0 {
        return Err(text_file_too_large());
    }
    Ok(bytes)
}

/// Makes a path absolute without resolving symbolic links or requiring the target to exist.
///
/// # Errors
/// Returns the error from [`std::path::absolute`].
///
/// # Examples
/// ```
/// assert!(sofi_fs::absolute("out.rs")?.is_absolute());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn absolute(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::path::absolute(path)
}

/// Resolves symbolic links and returns the absolute path of an existing entry.
///
/// # Errors
/// Returns the error from [`fs::canonicalize`] if the path cannot be resolved.
///
/// # Examples
/// ```
/// let root = sofi_fs::canonicalize(".")?;
/// assert_eq!(sofi_fs::canonicalize("src/..")?, root);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// Reads metadata, following symbolic links.
///
/// # Errors
/// Returns the error from [`fs::metadata`] if the target cannot be inspected.
///
/// # Examples
/// ```
/// assert!(sofi_fs::metadata("Cargo.toml")?.is_file());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    fs::metadata(path)
}

/// Reads metadata without following the last symbolic link.
///
/// # Errors
/// Returns the error from [`fs::symlink_metadata`] if the entry cannot be inspected.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// assert!(!sofi_fs::symlink_metadata(file.path())?.is_symlink());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    fs::symlink_metadata(path)
}

/// Lists a directory's immediate children in filesystem order.
///
/// # Errors
/// Returns the error opening the directory. Individual entries may also fail.
///
/// # Examples
/// ```
/// let entries = sofi_fs::read_dir("src")?.collect::<std::io::Result<Vec<_>>>()?;
/// assert!(entries.iter().any(|entry| entry.file_name() == "lib.rs"));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_dir(path: impl AsRef<Path>) -> io::Result<fs::ReadDir> {
    fs::read_dir(path)
}

/// Reads an entire binary asset without the size limit of [`read_text_bytes`].
///
/// # Errors
/// Returns the error opening or reading the file.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// std::fs::write(file.path(), [0xff])?;
/// assert_eq!(sofi_fs::read(file.path())?, [0xff]);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// Creates a directory and any missing ancestors.
///
/// # Errors
/// Returns the error creating any component of the path.
///
/// # Examples
/// ```
/// let root = tempfile::tempdir()?;
/// sofi_fs::create_dir_all(root.path().join("out/assets"))?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir_all(path)
}

/// Removes a file without checking ownership or contents.
///
/// # Errors
/// Returns the error from [`fs::remove_file`], including a missing target.
///
/// # Examples
/// ```
/// # let root = tempfile::tempdir()?;
/// # let stale = root.path().join("old.rs");
/// # std::fs::write(&stale, b"old")?;
/// let original = sofi_fs::OutputSnapshot::from(b"old".as_slice());
/// original.verify(&stale)?;
/// sofi_fs::remove_file(&stale)?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    fs::remove_file(path)
}

/// Opens a file for reading.
///
/// # Errors
/// Returns the error from [`File::open`].
///
/// # Examples
/// See [`read_file_bytes`].
pub fn open(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(path)
}

/// Checks whether a path exists, returning `false` on errors.
///
/// # Examples
/// ```
/// assert!(sofi_fs::exists(std::path::Path::new("Cargo.toml")));
/// ```
#[must_use]
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Checks for a regular file, following links and returning `false` on errors.
///
/// # Examples
/// ```
/// assert!(sofi_fs::is_file(std::path::Path::new("Cargo.toml")));
/// ```
#[must_use]
pub fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// Checks for a directory, following links and returning `false` on errors.
///
/// # Examples
/// ```
/// assert!(sofi_fs::is_dir(std::path::Path::new("src")));
/// ```
#[must_use]
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// Checks whether the last component is a symbolic link, returning `false` on errors.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// assert!(!sofi_fs::is_symlink(file.path()));
/// # Ok::<(), std::io::Error>(())
/// ```
#[must_use]
pub fn is_symlink(path: &Path) -> bool {
    path.is_symlink()
}

/// Moves an entry to its destination on the same filesystem.
///
/// # Errors
/// Returns the error from [`fs::rename`] if the move fails.
///
/// # Examples
/// ```
/// let dir = tempfile::tempdir()?;
/// let pending = dir.path().join("pending");
/// sofi_fs::create_dir_all(&pending)?;
/// sofi_fs::rename(pending, dir.path().join("ready"))?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    fs::rename(from, to)
}

/// Writes a replacement through a temporary file beside the destination.
///
/// # Errors
/// Returns an error if staging or persisting fails.
///
/// # Examples
/// ```
/// let root = tempfile::tempdir()?;
/// let index = root.path().join("cache/index");
/// sofi_fs::replace(&index, b"new")?;
/// assert_eq!(sofi_fs::read(&index)?, b"new");
/// # Ok::<(), std::io::Error>(())
/// ```
#[cfg(feature = "packages")]
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "output has no directory"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}

/// Allocates a temporary staging directory on the destination filesystem.
///
/// # Errors
/// Returns an error if directory creation fails.
///
/// # Examples
/// ```
/// let root = tempfile::tempdir()?;
/// let staging = sofi_fs::staging_dir(root.path())?;
/// sofi_fs::replace(&staging.path().join("package.json"), b"{}")?;
/// # Ok::<(), std::io::Error>(())
/// ```
#[cfg(feature = "packages")]
pub fn staging_dir(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(parent)
}

/// Returns nanoseconds since the Unix epoch, or `None` for unavailable or earlier timestamps.
///
/// # Examples
/// ```
/// let index = sofi_fs::open("Cargo.toml")?;
/// let stamp = sofi_fs::modified_nanos(&index);
/// # Ok::<(), std::io::Error>(())
/// ```
#[must_use]
pub fn modified_nanos(file: &File) -> Option<u128> {
    file.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
}

/// Queries an entry's type without following symbolic links.
///
/// # Errors
/// Returns the filesystem error when the type cannot be determined.
///
/// # Examples
/// ```
/// let kinds = sofi_fs::read_dir("src")?
///     .map(|entry| sofi_fs::file_type(&entry?))
///     .collect::<std::io::Result<Vec<_>>>()?;
/// assert!(kinds.iter().any(std::fs::FileType::is_file));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn file_type(entry: &DirEntry) -> io::Result<fs::FileType> {
    entry.file_type()
}

#[cfg(test)]
mod tests {
    use std::io;

    use crate::read_bounded_bytes;

    #[test]
    fn oversized_text_stream_reads_only_one_extra_byte() {
        let mut bytes = &b"abcde"[..];
        assert_eq!(
            read_bounded_bytes(&mut bytes, 3).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert_eq!(bytes, b"e");
        assert_eq!(read_bounded_bytes(bytes, 1).unwrap(), b"e");
    }
}
