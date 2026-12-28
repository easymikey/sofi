//! Walk source packages and vendor outputs with distinct selection and symlink rules.

use std::{
    fs::{self, DirEntry},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use sofi_core::file::{self, Cause};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirPresence {
    Exists,
    Missing,
}

/// Lists package files, including explicitly selected bundles in test or documentation folders.
pub(crate) fn package_files(
    package_root: &Path,
    vendor_root: Option<&Path>,
    selected_paths: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, file::Error> {
    if selected_paths.is_some()
        && fs::symlink_metadata(package_root)
            .map_err(|error| file::Error::Read {
                path: package_root.to_owned(),
                cause: Cause::from(&error),
            })?
            .is_symlink()
    {
        return Ok(Vec::new());
    }
    let excluded_output = vendor_root
        .map(|output| output_within_package(package_root, output))
        .transpose()?
        .flatten();
    let selected_files = selected_paths
        .map(|paths| paths.iter().map(|path| package_root.join(path)).collect::<Vec<_>>());
    walk(package_root, |entry| {
        visit_package_entry(entry, excluded_output.as_deref(), selected_files.as_deref())
    })
    .map(|files| relative_paths(package_root, &files))
}

// Resolve aliases once, then compare entries using the same paths the directory walk emits.
fn output_within_package(
    package_root: &Path,
    vendor_root: &Path,
) -> Result<Option<PathBuf>, file::Error> {
    if real_directory(vendor_root)? == DirPresence::Missing {
        return Ok(None);
    }
    let output = match fs::canonicalize(vendor_root) {
        Ok(real) => real,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(file::Error::Read {
                path: vendor_root.to_owned(),
                cause: Cause::from(&error),
            });
        }
    };
    let root = fs::canonicalize(package_root).map_err(|error| file::Error::Read {
        path: package_root.to_owned(),
        cause: Cause::from(&error),
    })?;
    Ok(output.strip_prefix(root).ok().map(|relative| package_root.join(relative)))
}

fn relative_paths(dir: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().filter_map(|file| file.strip_prefix(dir).ok()).map(Path::to_path_buf).collect()
}

/// Lists every file in the vendor output under `destination`, including hidden files and source-excluded names.
pub(crate) fn vendored_files(
    destination: &Path,
    vendor_root: &Path,
) -> Result<Vec<PathBuf>, file::Error> {
    match vendor_dir_exists(destination, vendor_root)? {
        DirPresence::Exists => {
            walk(destination, visit_vendored_entry).map(|files| relative_paths(destination, &files))
        }
        DirPresence::Missing => Ok(Vec::new()),
    }
}

/// Checks the output path from its root down so even a dangling scope link is reported.
fn vendor_dir_exists(destination: &Path, vendor_root: &Path) -> Result<DirPresence, file::Error> {
    if destination != vendor_root
        && let Some(parent) =
            destination.parent().filter(|p| !p.as_os_str().is_empty() && p.starts_with(vendor_root))
        && vendor_dir_exists(parent, vendor_root)? == DirPresence::Missing
    {
        return Ok(DirPresence::Missing);
    }
    real_directory(destination)
}

// A trailing slash or `/.` would make the OS follow a final link even for lstat.
pub(crate) fn real_directory(destination: &Path) -> Result<DirPresence, file::Error> {
    match fs::symlink_metadata(destination.components().as_path()) {
        Ok(meta) if meta.is_symlink() => Err(file::Error::Symlink { link: destination.to_owned() }),
        Ok(meta) if meta.is_dir() => Ok(DirPresence::Exists),
        Ok(_) => Err(file::Error::Read {
            path: destination.to_owned(),
            cause: ErrorKind::NotADirectory.into(),
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(DirPresence::Missing),
        Err(error) => {
            Err(file::Error::Read { path: destination.to_owned(), cause: Cause::from(&error) })
        }
    }
}

fn visit_vendored_entry(entry: &DirEntry) -> Result<Vec<PathBuf>, file::Error> {
    let path = entry.path();
    let kind = entry
        .file_type()
        .map_err(|error| file::Error::Read { path: path.clone(), cause: Cause::from(&error) })?;
    if kind.is_dir() {
        walk(&path, visit_vendored_entry)
    } else if kind.is_file() {
        Ok(vec![path])
    } else if kind.is_symlink() {
        Err(file::Error::Symlink { link: path })
    } else {
        Err(file::Error::Read { path, cause: ErrorKind::InvalidData.into() })
    }
}

/// The files under `dir`, each with `dir` in front.
fn walk(
    dir: &Path,
    visit: impl Fn(&DirEntry) -> Result<Vec<PathBuf>, file::Error>,
) -> Result<Vec<PathBuf>, file::Error> {
    let unreadable =
        |error: io::Error| file::Error::Read { path: dir.to_owned(), cause: Cause::from(&error) };
    let groups = fs::read_dir(dir)
        .map_err(unreadable)?
        .map(|entry| visit(&entry.map_err(unreadable)?))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(groups.into_iter().flatten().collect())
}

/// The files of one directory `entry`: itself, or those under it.
fn visit_package_entry(
    entry: &DirEntry,
    excluded_output: Option<&Path>,
    selected: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, file::Error> {
    let path = entry.path();
    if selected.is_some_and(|files| !files.iter().any(|file| file.starts_with(&path))) {
        return Ok(Vec::new());
    }
    let kind = entry
        .file_type()
        .map_err(|error| file::Error::Read { path: path.clone(), cause: Cause::from(&error) })?;
    let name = entry.file_name();
    if selected.is_none() && !sofi_core::package_json::ordinary_package_name(&name, kind.is_dir()) {
        return Ok(Vec::new());
    }
    let skip_subtree = selected
        .is_some_and(|files| name.eq_ignore_ascii_case("node_modules") || files.contains(&path));
    if kind.is_dir() && !skip_subtree && excluded_output != Some(path.as_path()) {
        walk(&path, |child| visit_package_entry(child, excluded_output, selected))
    } else if kind.is_file() && selected.is_none_or(|files| files.contains(&path)) {
        Ok(vec![path])
    } else {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};
    #[cfg(unix)]
    use std::{io::ErrorKind, path::Path};

    #[cfg(unix)]
    use rstest::rstest;
    #[cfg(unix)]
    use sofi_core::file::{self, Cause};

    #[cfg(unix)]
    use crate::shell::filesystem::chmod;
    use crate::shell::listing::{package_files, vendored_files};

    #[test]
    fn bundle_listing_enters_only_selected_documentation_and_test_paths() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let bundle = PathBuf::from("docs/tests/ui.min.js");
        let map = PathBuf::from("docs/tests/ui.min.js.map");
        let nested = PathBuf::from("docs/node_modules/other/ui.min.js");
        fs::create_dir_all(dir.join("docs/tests")).unwrap();
        fs::create_dir_all(dir.join("docs/node_modules/other")).unwrap();
        fs::write(dir.join(&bundle), []).unwrap();
        fs::write(dir.join(&map), []).unwrap();
        fs::write(dir.join(&nested), []).unwrap();
        assert_eq!(package_files(dir, None, None).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            package_files(dir, None, Some(&[bundle.clone(), nested])).unwrap(),
            core::slice::from_ref(&bundle)
        );
        let selected = [bundle, map];
        let found: std::collections::BTreeSet<_> =
            package_files(dir, None, Some(&selected)).unwrap().into_iter().collect();
        assert_eq!(found, selected.into_iter().collect());
    }

    #[cfg(unix)]
    #[test]
    fn bundle_listing_skips_linked_files_directories_and_package_roots() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let outside = tempfile::tempdir().unwrap();
        let bundle = PathBuf::from("ui.min.js");
        fs::write(outside.path().join(&bundle), []).unwrap();
        std::os::unix::fs::symlink(outside.path().join(&bundle), dir.join(&bundle)).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.join("docs")).unwrap();
        let selected = [bundle.clone(), Path::new("docs").join(&bundle)];
        assert_eq!(package_files(dir, None, Some(&selected)).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            package_files(&dir.join("docs"), None, Some(&[bundle])).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn vendored_listing_includes_hidden_files_and_source_exclusions_relative_to_the_package() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("pkg@1");
        assert_eq!(vendored_files(&dir, temp.path()).unwrap(), Vec::<PathBuf>::new());
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(dir.join("docs/.stale"), []).unwrap();
        assert_eq!(vendored_files(&dir, temp.path()).unwrap(), [PathBuf::from("docs/.stale")]);
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_preserves_the_read_error_of_an_inaccessible_directory() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private");
        fs::create_dir(&path).unwrap();
        chmod(&path, 0).unwrap();
        // A privileged process may still have access.
        let expected = fs::read_dir(&path)
            .map(|_| Vec::new())
            .map_err(|error| file::Error::Read { path: path.clone(), cause: Cause::from(&error) });
        let files = vendored_files(temp.path(), temp.path());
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
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let out = temp.path().join("vendor");
        assert_eq!(
            vendored_files(&out.join("@scope/pkg@1"), &out),
            Err(file::Error::Symlink { link })
        );
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_refuses_a_dangling_link() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("bundle.min.js");
        std::os::unix::fs::symlink("missing", &link).unwrap();
        assert_eq!(vendored_files(temp.path(), temp.path()), Err(file::Error::Symlink { link }));
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_refuses_a_socket() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("socket");
        let _socket = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        assert_eq!(
            vendored_files(temp.path(), temp.path()),
            Err(file::Error::Read { path, cause: ErrorKind::InvalidData.into() })
        );
    }
}
