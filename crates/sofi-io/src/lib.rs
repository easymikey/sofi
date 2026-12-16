//! Filesystem and process adapters shared by Sofi's build scripts and CLI.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

use std::{
    fs,
    io::{self, Read, Write as _},
    path::{Path, PathBuf},
};

mod stage;
pub use stage::StagedFile;
mod watch;
pub use std::fs::{DirEntry, File, Metadata};
pub use watch::absent_watch_path;

const MAX_TEXT_FILE_BYTES: u32 = 64 * 1024 * 1024;

/// The error reported by bounded text probes.
#[must_use]
pub fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, "text file exceeds 64 MiB")
}

// Metadata is only an early rejection: streams and growing files must obey the same limit.
/// Read at most 64 MiB from a text input, without decoding it.
///
/// # Errors
/// Returns the underlying I/O error or [`io::ErrorKind::FileTooLarge`].
///
/// # Examples
/// ```
/// let bytes = sofi_io::read_text_bytes(std::path::Path::new("Cargo.toml"))?;
/// assert!(!bytes.is_empty());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_text_bytes(path: &Path) -> io::Result<Vec<u8>> {
    file_bytes(File::open(path)?)
}

/// Read an already opened text input with the same bound as [`read_text_bytes`].
///
/// # Errors
/// Returns the underlying I/O error or [`io::ErrorKind::FileTooLarge`].
pub fn file_bytes(file: File) -> io::Result<Vec<u8>> {
    if file.metadata().is_ok_and(|meta| meta.len() > u64::from(MAX_TEXT_FILE_BYTES)) {
        return Err(too_large());
    }
    bounded_bytes(file, MAX_TEXT_FILE_BYTES)
}

fn bounded_bytes(reader: impl Read, limit: u32) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(u64::from(limit) + 1);
    limited.read_to_end(&mut bytes)?;
    if limited.limit() == 0 {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Format standalone Rust code, returning it unchanged when rustfmt is missing.
///
/// # Errors
/// Returns an error on process failure or invalid UTF-8 output.
pub fn rustfmt(code: String) -> io::Result<String> {
    use std::process::{Command, Stdio};
    let mut child = match Command::new("rustfmt")
        .args(["--emit", "stdout", "--edition", "2024"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(code),
        result => result?,
    };
    let mut stdin = child.stdin.take().ok_or_else(|| io::Error::other("missing rustfmt stdin"))?;
    let written = stdin.write_all(code.as_bytes());
    drop(stdin);
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "rustfmt {}: {}",
            output.status,
            String::from_utf8(output.stderr).map_err(io::Error::other)?
        )));
    }
    written?;
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

/// Standard output for build script directives.
#[must_use]
pub fn stdout() -> io::Stdout {
    io::stdout()
}

/// A process environment value, without Unicode conversion.
#[must_use]
pub fn var_os(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

/// Location of the current executable.
/// # Errors
/// Returns the OS error when the executable cannot be located.
pub fn current_exe() -> io::Result<PathBuf> {
    std::env::current_exe()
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

/// Whether an existing output has exactly the given contents.
/// # Errors
/// Returns an error if the output cannot be opened or checked.
pub fn unchanged(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut buffer = [0; 8192];
    let equal = bytes.chunks(buffer.len()).all(|chunk| {
        buffer
            .get_mut(..chunk.len())
            .is_some_and(|part| file.read_exact(part).is_ok() && part == chunk)
    });
    Ok(equal && file.read(&mut buffer)? == 0)
}

#[cfg(feature = "packages")]
/// Write a replacement through a temporary file beside the destination.
/// # Errors
/// Returns an error if staging or persisting fails.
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

#[cfg(feature = "packages")]
/// Allocate a private staging directory on the destination filesystem.
/// # Errors
/// Returns an error if directory creation fails.
pub fn staging_dir(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(parent)
}

#[cfg(feature = "fixtures")]
/// Filesystem fixtures for adapter tests.
pub mod fixtures;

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
