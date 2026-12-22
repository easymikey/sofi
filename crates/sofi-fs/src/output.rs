//! Compare existing output without buffering whole files or applying source limits.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Seek as _},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};

use crate::stage::OutputSnapshot;

/// Lists immediate Rust siblings outside the planned outputs in a checked module directory.
/// Paths are relative to `root`. A missing directory has no siblings.
///
/// # Errors
/// Returns the underlying directory or file inspection error.
///
/// # Examples
/// ```
/// use std::path::Path;
/// let root = tempfile::tempdir()?;
/// let files = sofi_fs::module_siblings(root.path(), Path::new("ui"), &Default::default())?;
/// assert!(files.is_empty());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn module_siblings(
    root: &Path,
    dir: &Path,
    planned: &BTreeMap<PathBuf, String>,
) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root.join(dir)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let listed = entries
        .map(|entry| Ok(dir.join(entry?.file_name())))
        .collect::<io::Result<BTreeSet<_>>>()?;
    // On a case-insensitive volume a listed MOD.rs may already be the planned mod.rs.
    let alternate_spellings = planned
        .range(dir.to_path_buf()..)
        .map(|(path, _)| path)
        .take_while(|path| path.starts_with(dir))
        .filter(|path| path.parent() == Some(dir) && !listed.contains(*path))
        .map(|path| existing_spelling(root, path))
        .filter_map(Result::transpose)
        .collect::<io::Result<BTreeSet<_>>>()?;
    Ok(listed
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .filter(|path| !planned.contains_key(path) && !alternate_spellings.contains(path))
        .collect())
}

fn existing_spelling(root: &Path, path: &Path) -> io::Result<Option<PathBuf>> {
    let output_path = root.join(path);
    // Never follow a link here. The caller checks every planned path separately.
    match fs::symlink_metadata(&output_path) {
        Ok(meta) if meta.is_file() => {
            Ok(fs::canonicalize(output_path)?.file_name().map(|name| path.with_file_name(name)))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Checks whether an existing output has exactly the given contents.
/// # Errors
/// Returns an error if the output cannot be opened or checked.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// assert!(sofi_fs::unchanged(file.path(), b"")?);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn unchanged(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    contents_match(&mut File::open(path)?, bytes)
}

fn contents_match(file: &mut File, mut remaining: &[u8]) -> io::Result<bool> {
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

/// Reports how a managed output compares with its planned contents.
///
/// # Examples
/// See [`compare_output`].
#[derive(Debug, PartialEq, Eq)]
pub enum OutputStatus<T> {
    /// Nothing exists at this path.
    Missing,
    /// The file lacks the required prefix or is not UTF-8.
    Foreign,
    /// The generated file already contains the planned text.
    Unchanged,
    /// A generated file differs or is stale. Holds the result of the requested read.
    Changed(T),
}

/// Checks ownership and compares a generated output, including stale files (`None`).
/// Only passes a changed or stale generated file to `on_change`, rewound for optional diffs.
///
/// # Errors
/// Returns any error opening, reading or repositioning the file, except a missing path.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// let status = sofi_fs::compare_output(file.path(), "// generated", None, std::io::read_to_string)?;
/// assert!(matches!(status, sofi_fs::OutputStatus::Foreign));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn compare_output<T>(
    path: &Path,
    header: &str,
    expected: Option<&str>,
    on_change: impl FnOnce(File) -> io::Result<T>,
) -> io::Result<OutputStatus<T>> {
    classify(path, header, expected, |_| {})?.try_map_changed(|mut file| {
        file.rewind()?;
        on_change(file)
    })
}

/// Compares an output like [`compare_output`], fingerprinting the same bytes checked for
/// ownership so an intervening edit cannot become the plan's baseline on a second read.
///
/// # Errors
/// Returns any error opening, reading or repositioning the file, except a missing path.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// std::fs::write(file.path(), b"// generated")?;
/// let status = sofi_fs::snapshot_output(file.path(), "// generated", None)?;
/// assert!(matches!(status, sofi_fs::OutputStatus::Changed(_)));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn snapshot_output(
    path: &Path,
    header: &str,
    expected: Option<&str>,
) -> io::Result<OutputStatus<OutputSnapshot>> {
    let mut hash = Sha256::new();
    classify(path, header, expected, |chunk| hash.update(chunk))?
        .try_map_changed(|_| Ok(OutputSnapshot::Present(hash.finalize().into())))
}

impl OutputStatus<File> {
    fn try_map_changed<T>(
        self,
        on_change: impl FnOnce(File) -> io::Result<T>,
    ) -> io::Result<OutputStatus<T>> {
        match self {
            Self::Missing => Ok(OutputStatus::Missing),
            Self::Foreign => Ok(OutputStatus::Foreign),
            Self::Unchanged => Ok(OutputStatus::Unchanged),
            Self::Changed(file) => on_change(file).map(OutputStatus::Changed),
        }
    }
}

fn classify(
    path: &Path,
    header: &str,
    expected: Option<&str>,
    observe_chunk: impl FnMut(&[u8]),
) -> io::Result<OutputStatus<File>> {
    let mut file = match File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(OutputStatus::Missing),
        result => result?,
    };
    if let Some(text) = expected.filter(|text| text.starts_with(header))
        && contents_match(&mut file, text.as_bytes())?
    {
        return Ok(OutputStatus::Unchanged);
    }
    file.rewind()?;
    if has_generated_text(&mut file, header, observe_chunk)? {
        Ok(OutputStatus::Changed(file))
    } else {
        Ok(OutputStatus::Foreign)
    }
}

fn has_generated_text(
    file: &mut File,
    header: &str,
    mut observe_chunk: impl FnMut(&[u8]),
) -> io::Result<bool> {
    let mut buffer = vec![0; header.len()];
    match file.read_exact(&mut buffer) {
        Ok(()) if buffer == header.as_bytes() => buffer.clear(),
        Ok(()) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(error) => return Err(error),
    }
    observe_chunk(header.as_bytes());
    while file.take(8192).read_to_end(&mut buffer)? != 0 {
        let valid_len = match str::from_utf8(&buffer) {
            Ok(_) => buffer.len(),
            // Carry an incomplete code point into the next chunk.
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => return Ok(false),
        };
        observe_chunk(buffer.get(..valid_len).ok_or(io::ErrorKind::InvalidData)?);
        drop(buffer.drain(..valid_len));
    }
    Ok(buffer.is_empty())
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use crate::{
        output::{OutputStatus, compare_output, snapshot_output, unchanged},
        stage::OutputSnapshot,
    };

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

    #[test]
    fn stale_files_must_be_utf8_through_the_last_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.rs");
        let header = "// generated";
        let text = format!("{header}{}🎵", "a".repeat(8191));
        let status = || compare_output(&path, header, None, io::read_to_string).unwrap();
        fs::write(&path, &text).unwrap();
        assert_eq!(status(), OutputStatus::Changed(text.clone()));
        assert_eq!(
            snapshot_output(&path, header, None).unwrap(),
            OutputStatus::Changed(OutputSnapshot::from(text.as_bytes()))
        );
        fs::write(&path, &text.as_bytes()[..text.len() - 1]).unwrap();
        assert_eq!(status(), OutputStatus::Foreign);
        assert_eq!(snapshot_output(&path, header, None).unwrap(), OutputStatus::Foreign);
        fs::write(&path, [text.as_bytes(), &[0xff]].concat()).unwrap();
        assert_eq!(status(), OutputStatus::Foreign);
    }
}
