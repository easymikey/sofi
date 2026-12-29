//! Bounded file reads and raw filesystem adapters for `crates::files`.

#[cfg(feature = "build")]
pub(crate) use std::fs::DirEntry;
#[cfg(feature = "build")]
pub(crate) use std::fs::Metadata;
#[cfg(any(feature = "build", test))]
pub(crate) use std::fs::read;
#[cfg(any(feature = "build", test))]
pub(crate) use std::fs::read_dir;
#[cfg(any(feature = "build", test))]
pub(crate) use std::fs::remove_file;
#[cfg(any(feature = "build", test))]
pub(crate) use std::fs::rename;
#[cfg(feature = "build")]
use std::io::Write as _;
pub(crate) use std::{
    fs::{File, canonicalize, create_dir_all, metadata, symlink_metadata},
    path::absolute,
};
use std::{
    io::{self, Read},
    path::Path,
};

#[cfg(any(feature = "build", test))]
pub(crate) fn open(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(path)
}

const MAX_TEXT_FILE_BYTES: u32 = 64 * 1024 * 1024;

/// Returns the error reported by oversized text probes.
#[must_use]
pub(crate) fn text_file_too_large() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, "text file exceeds 64 MiB")
}

/// Reads a text input of at most 64 MiB without decoding it.
///
/// # Errors
/// Returns the underlying I/O error or [`io::ErrorKind::FileTooLarge`].
///
/// # Examples
/// ```
/// let bytes = sofi::cli_files::read_text_bytes(std::path::Path::new("Cargo.toml"))?;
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
pub(crate) fn read_file_bytes(file: File) -> io::Result<Vec<u8>> {
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    if len > u64::from(MAX_TEXT_FILE_BYTES) {
        return Err(text_file_too_large());
    }
    let capacity = usize::try_from(len).map_err(|_| text_file_too_large())?;
    read_with_limit(file, MAX_TEXT_FILE_BYTES, capacity)
}

fn read_with_limit(reader: impl Read, max_bytes: u32, capacity: usize) -> io::Result<Vec<u8>> {
    // Metadata alone cannot enforce the limit for streams and growing files.
    let mut bytes = Vec::with_capacity(capacity);
    let mut limited = reader.take(u64::from(max_bytes) + 1);
    limited.read_to_end(&mut bytes)?;
    if limited.limit() == 0 {
        return Err(text_file_too_large());
    }
    Ok(bytes)
}

/// Checks whether a path exists, returning `false` on errors.
#[cfg(feature = "build")]
#[must_use]
pub(crate) fn exists(path: &Path) -> bool {
    path.exists()
}

/// Checks for a regular file, following links and returning `false` on errors.
#[must_use]
pub(crate) fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// Writes a replacement through a temporary file beside the destination.
///
/// # Errors
/// Returns an error if staging or persisting fails.
#[cfg(feature = "build")]
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "output has no directory"))?;
    create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}

/// Allocates a temporary staging directory on the destination filesystem.
///
/// # Errors
/// Returns an error if directory creation fails.
#[cfg(feature = "build")]
pub(crate) fn staging_dir(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(parent)
}

/// Returns nanoseconds since the Unix epoch, or `None` for unavailable or earlier timestamps.
#[cfg(feature = "build")]
#[must_use]
pub(crate) fn modified_nanos(file: &File) -> Option<u128> {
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
#[cfg(feature = "build")]
pub(crate) fn file_type(entry: &DirEntry) -> io::Result<std::fs::FileType> {
    entry.file_type()
}

#[cfg(test)]
mod tests {
    use std::io;

    use crate::files::bounded::{
        open, read_file_bytes, read_text_bytes, read_with_limit, text_file_too_large,
    };

    #[test]
    fn oversized_text_stream_reads_only_one_extra_byte() {
        let mut bytes = &b"abcde"[..];
        let err = read_with_limit(&mut bytes, 3, 2).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::FileTooLarge);
        assert_eq!(bytes, b"e");
        assert_eq!(read_with_limit(bytes, 1, 0).unwrap(), b"e");
    }

    #[test]
    fn text_file_too_large_reports_file_too_large_kind() {
        assert_eq!(text_file_too_large().kind(), io::ErrorKind::FileTooLarge);
    }

    #[test]
    fn read_file_bytes_reads_opened_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        std::fs::write(&path, b"hello").unwrap();
        let file = open(&path).unwrap();
        assert_eq!(read_file_bytes(file).unwrap(), b"hello");
        assert_eq!(read_text_bytes(&path).unwrap(), b"hello");
    }
}
