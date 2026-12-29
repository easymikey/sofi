//! Compare requested files without retaining previous contents.
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

/// Checks whether an existing output has exactly the given contents.
/// # Errors
/// Returns an error if the output cannot be opened or checked.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// assert!(sofi::cli_files::unchanged(file.path(), b"")?);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn unchanged(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut remaining = bytes;
    let mut buffer = [0; 8192];
    loop {
        let count = match file.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Ok(0) => return Ok(remaining.is_empty()),
            result => result?,
        };
        let chunk = buffer.get(..count).ok_or(io::ErrorKind::InvalidData)?;
        remaining = match remaining.strip_prefix(chunk) {
            Some(rest) => rest,
            None => return Ok(false),
        };
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::files::output::unchanged;

    #[test]
    fn comparison_reports_read_errors_instead_of_a_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        unchanged(dir.path(), b"expected").unwrap_err();
    }

    #[test]
    fn comparison_checks_both_ends_and_reports_differences_in_the_middle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output");
        fs::write(&path, b"abc").unwrap();
        assert!(unchanged(&path, b"abc").unwrap());
        assert!(!unchanged(&path, b"ab").unwrap());
        assert!(!unchanged(&path, b"abcd").unwrap());
        assert!(!unchanged(&path, b"axc").unwrap());
    }
}
