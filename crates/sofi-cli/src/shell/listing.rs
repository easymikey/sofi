//! Walk source packages and vendor outputs with distinct selection and symlink rules.

use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use sofi_core::file::{Cause, Error as FileError};

/// Lists package files, including explicitly selected bundles in test or documentation folders.
pub(crate) fn list_package_files(
    dir: &Path,
    output_root: Option<&Path>,
    selected: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, FileError> {
    if selected.is_some()
        && std::fs::symlink_metadata(dir)
            .map_err(|error| FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) })?
            .is_symlink()
    {
        return Ok(Vec::new());
    }
    let excluded_output =
        output_root.map(|output| nested_output(dir, output)).transpose()?.flatten();
    let selected_paths =
        selected.map(|paths| paths.iter().map(|path| dir.join(path)).collect::<Vec<_>>());
    walk(dir, |entry| {
        package_entry_files(entry, excluded_output.as_deref(), selected_paths.as_deref())
    })
    .map(|files| relative_paths(dir, &files))
}

// Resolve aliases once, then compare entries using the same paths the directory walk emits.
fn nested_output(dir: &Path, output_root: &Path) -> Result<Option<PathBuf>, FileError> {
    let output = match std::fs::canonicalize(output_root) {
        Ok(real) => real,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(FileError::Read {
                path: output_root.to_owned(),
                cause: Cause::from(&error),
            });
        }
    };
    let root = std::fs::canonicalize(dir)
        .map_err(|error| FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) })?;
    Ok(output.strip_prefix(root).ok().map(|relative| dir.join(relative)))
}

fn relative_paths(dir: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().filter_map(|file| file.strip_prefix(dir).ok()).map(Path::to_path_buf).collect()
}

/// Lists every file in the vendor output under `dir`, including hidden files and source-excluded names.
pub(crate) fn list_vendored_files(
    dir: &Path,
    output_root: &Path,
) -> Result<Vec<PathBuf>, FileError> {
    if vendor_dir_exists(dir, output_root)? {
        walk(dir, vendored_entry_files).map(|files| relative_paths(dir, &files))
    } else {
        Ok(Vec::new())
    }
}

/// Checks the output path from its root down so even a dangling scope link is reported.
fn vendor_dir_exists(dir: &Path, output_root: &Path) -> Result<bool, FileError> {
    if dir != output_root
        && let Some(parent) =
            dir.parent().filter(|p| !p.as_os_str().is_empty() && p.starts_with(output_root))
        && !vendor_dir_exists(parent, output_root)?
    {
        return Ok(false);
    }
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_symlink() => Err(FileError::Symlink { link: dir.to_owned() }),
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => {
            Err(FileError::Read { path: dir.to_owned(), cause: ErrorKind::NotADirectory.into() })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) }),
    }
}

fn vendored_entry_files(entry: &std::fs::DirEntry) -> Result<Vec<PathBuf>, FileError> {
    let path = entry.path();
    let kind = entry
        .file_type()
        .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) })?;
    if kind.is_dir() {
        walk(&path, vendored_entry_files)
    } else if kind.is_file() {
        Ok(vec![path])
    } else if kind.is_symlink() {
        Err(FileError::Symlink { link: path })
    } else {
        Err(FileError::Read { path, cause: ErrorKind::InvalidData.into() })
    }
}

enum EntryFiles<I, E> {
    Items(I),
    Error(Option<E>),
}

impl<T, I: Iterator<Item = T>, E> Iterator for EntryFiles<I, E> {
    type Item = Result<T, E>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Items(iter) => iter.next().map(Ok),
            Self::Error(err) => err.take().map(Err),
        }
    }
}

/// The files under `dir`, each with `dir` in front.
fn walk(
    dir: &Path,
    files_for_entry: impl Fn(&std::fs::DirEntry) -> Result<Vec<PathBuf>, FileError>,
) -> Result<Vec<PathBuf>, FileError> {
    let unreadable =
        |error: io::Error| FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) };
    std::fs::read_dir(dir)
        .map_err(unreadable)?
        .flat_map(|result| {
            match result.map_err(unreadable).and_then(|entry| files_for_entry(&entry)) {
                Ok(paths) => EntryFiles::Items(paths.into_iter()),
                Err(error) => EntryFiles::Error(Some(error)),
            }
        })
        .collect()
}

/// The files of one directory `entry`: itself, or those under it.
fn package_entry_files(
    entry: &std::fs::DirEntry,
    excluded_output: Option<&Path>,
    selected: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, FileError> {
    let path = entry.path();
    if selected.is_some_and(|files| !files.iter().any(|file| file.starts_with(&path))) {
        return Ok(Vec::new());
    }
    let kind = entry
        .file_type()
        .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) })?;
    let name = entry.file_name();
    if selected.is_none() && !sofi_core::package_json::ordinary_package_name(&name, kind.is_dir()) {
        return Ok(Vec::new());
    }
    let skip_directory = selected
        .is_some_and(|files| name.eq_ignore_ascii_case("node_modules") || files.contains(&path));
    if kind.is_dir() && !skip_directory && excluded_output != Some(path.as_path()) {
        walk(&path, |child| package_entry_files(child, excluded_output, selected))
    } else if kind.is_file() && selected.is_none_or(|files| files.contains(&path)) {
        Ok(vec![path])
    } else {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::{io::ErrorKind, path::Path};

    #[cfg(unix)]
    use rstest::rstest;
    #[cfg(unix)]
    use sofi_core::file::{Cause, Error as FileError};

    #[cfg(unix)]
    use crate::shell::chmod;
    use crate::shell::listing::{list_package_files, list_vendored_files};

    #[test]
    fn bundle_listing_enters_only_selected_documentation_and_test_paths() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let bundle = PathBuf::from("docs/tests/ui.min.js");
        let map = PathBuf::from("docs/tests/ui.min.js.map");
        let nested = PathBuf::from("docs/node_modules/other/ui.min.js");
        std::fs::create_dir_all(dir.join("docs/tests")).unwrap();
        std::fs::create_dir_all(dir.join("docs/node_modules/other")).unwrap();
        std::fs::write(dir.join(&bundle), []).unwrap();
        std::fs::write(dir.join(&map), []).unwrap();
        std::fs::write(dir.join(&nested), []).unwrap();
        assert_eq!(list_package_files(dir, None, None).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            list_package_files(dir, None, Some(&[bundle.clone(), nested])).unwrap(),
            core::slice::from_ref(&bundle)
        );
        let selected = [bundle, map];
        let found: std::collections::BTreeSet<_> =
            list_package_files(dir, None, Some(&selected)).unwrap().into_iter().collect();
        assert_eq!(found, selected.into_iter().collect());
    }

    #[cfg(unix)]
    #[test]
    fn bundle_listing_skips_linked_files_directories_and_package_roots() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let outside = tempfile::tempdir().unwrap();
        let bundle = PathBuf::from("ui.min.js");
        std::fs::write(outside.path().join(&bundle), []).unwrap();
        std::os::unix::fs::symlink(outside.path().join(&bundle), dir.join(&bundle)).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.join("docs")).unwrap();
        let selected = [bundle.clone(), Path::new("docs").join(&bundle)];
        assert_eq!(list_package_files(dir, None, Some(&selected)).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            list_package_files(&dir.join("docs"), None, Some(&[bundle])).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn vendored_listing_includes_hidden_files_and_source_exclusions_relative_to_the_package() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("pkg@1");
        assert_eq!(list_vendored_files(&dir, temp.path()).unwrap(), Vec::<PathBuf>::new());
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/.stale"), []).unwrap();
        assert_eq!(list_vendored_files(&dir, temp.path()).unwrap(), [PathBuf::from("docs/.stale")]);
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_preserves_the_read_error_of_an_inaccessible_directory() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private");
        std::fs::create_dir(&path).unwrap();
        chmod(&path, 0).unwrap();
        // A privileged process may still have access.
        let expected = std::fs::read_dir(&path)
            .map(|_| Vec::new())
            .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) });
        let files = list_vendored_files(temp.path(), temp.path());
        chmod(&path, 0o700).unwrap();
        assert_eq!(files, expected);
    }

    #[cfg(unix)]
    #[rstest]
    #[case::root("vendor")]
    #[case::scope("vendor/@scope")]
    #[case::package("vendor/@scope/pkg@1")]
    #[case::nested("vendor/@scope/pkg@1/sub")]
    fn vendored_listing_refuses_a_directory_link(#[case] link: &str) {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join(link);
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let out = temp.path().join("vendor");
        assert_eq!(
            list_vendored_files(&out.join("@scope/pkg@1"), &out),
            Err(FileError::Symlink { link })
        );
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_refuses_a_dangling_link() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("bundle.min.js");
        std::os::unix::fs::symlink("missing", &link).unwrap();
        assert_eq!(list_vendored_files(temp.path(), temp.path()), Err(FileError::Symlink { link }));
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_refuses_a_socket() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("socket");
        let _socket = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        assert_eq!(
            list_vendored_files(temp.path(), temp.path()),
            Err(FileError::Read { path, cause: ErrorKind::InvalidData.into() })
        );
    }
}
