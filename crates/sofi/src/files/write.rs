//! The shell: every write of the files sofi touches, and the read of the target
//! they replace. The pure core gets text in and gives text out; see
//! `plan::placement` for what this module carries out.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use sofi_types::reconcile::DiskEntry;

use crate::Error;
use sofi_io::StagedFile;

/// Returns a handle to standard output for build script directives.
pub(crate) fn stdout() -> std::io::Stdout {
    sofi_io::stdout()
}

pub use sofi_io::absent_watch_path;
/// Reads existing planned files and Rust sources in module directories as [`DiskEntry`] values,
/// keyed by path under `root`.
///
/// # Errors
///
/// Returns an error if a path crosses a symbolic link below `root`, a directory cannot be
/// listed, or an existing file cannot be read.
pub(crate) fn target_disk_entries(
    root: &Path,
    dirs: impl IntoIterator<Item = PathBuf>,
    planned: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeMap<PathBuf, DiskEntry>, Error> {
    let listed = dirs
        .into_iter()
        .map(|dir| list_rs(root, &dir))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten();
    let paths: BTreeSet<PathBuf> = listed.chain(planned).collect();
    paths
        .into_iter()
        .map(|path| {
            let full = root.join(&path);
            check_read(root, &full)?;
            Ok(read_disk_entry(&full)?.map(|entry| (path, entry)))
        })
        .filter_map(Result::transpose)
        .collect()
}

fn check_read(root: &Path, path: &Path) -> Result<(), Error> {
    match link_under(root, path).map_err(|source| Error::Read { path: path.to_owned(), source })? {
        Some(link) => Err(Error::Symlink { link }),
        None => Ok(()),
    }
}

fn list_rs(root: &Path, dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let full = root.join(dir);
    check_read(root, &full)?;
    match sofi_io::read_dir(&full) {
        Ok(entries) => entries
            .map(|entry| Ok(dir.join(entry?.file_name())))
            .collect::<Result<Vec<_>, std::io::Error>>(),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(source),
    }
    .map(|paths| {
        paths.into_iter().filter(|path| path.extension().is_some_and(|ext| ext == "rs")).collect()
    })
    .map_err(|source| Error::Read { path: full, source })
}

/// Writes the files `write` holds and removes `remove`, both under `root`,
/// creating directories: every file is written beside its place first, then
/// each moves into it, the `mod.rs` files last, so a failure while writing
/// leaves every file as it was.
pub(crate) fn apply(
    root: &Path,
    write: &BTreeMap<PathBuf, String>,
    remove: &BTreeSet<PathBuf>,
) -> Result<(), Error> {
    let (module_roots, other_files): (Vec<_>, Vec<_>) = write
        .iter()
        .map(|(path, text)| stage_file_under(root, &root.join(path), text.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .partition(|staged| staged.target().file_name().is_some_and(|name| name == "mod.rs"));
    other_files.into_iter().chain(module_roots).try_for_each(|staged| place(&staged))?;
    remove.iter().try_for_each(|path| remove_under(root, &root.join(path)))
}

/// Removes a stale generated file after checking its path under `root`.
///
/// # Errors
///
/// Returns an error if the path crosses a symbolic link below `root` or the file cannot be removed.
pub(crate) fn remove_under(root: &Path, path: &Path) -> Result<(), Error> {
    check_write(root, path)?;
    sofi_io::remove_file(path).map_err(|source| Error::Write { path: path.to_owned(), source })
}

/// `bytes` written beside `path`, after the links between `root` and `path`
/// are refused and its directories are made.
fn stage_file_under(root: &Path, path: &Path, bytes: &[u8]) -> Result<StagedFile, Error> {
    let failed = |source| Error::Write { path: path.to_path_buf(), source };
    check_write(root, path)?;
    path.parent().map(sofi_io::create_dir_all).unwrap_or(Ok(())).map_err(failed)?;
    StagedFile::new(path, bytes).map_err(failed)
}

fn check_write(root: &Path, path: &Path) -> Result<(), Error> {
    match link_under(root, path).map_err(|source| Error::Write { path: path.to_owned(), source })? {
        Some(link) => Err(Error::Symlink { link }),
        None => Ok(()),
    }
}

/// The first symbolic link at `path` or at a directory of it below `root`, if
/// there is one; `root` itself may be a link.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// assert_eq!(sofi::link_under(dir.path(), &dir.path().join("out/a.rs"))?, None);
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// The path falls outside the root, contains a parent component, or cannot be inspected.
pub fn link_under(root: &Path, path: &Path) -> std::io::Result<Option<PathBuf>> {
    let outside =
        || std::io::Error::new(ErrorKind::InvalidInput, "path is outside the output root");
    let relative = path.strip_prefix(root).map_err(|_| outside())?;
    if relative.components().any(|part| !matches!(part, Component::CurDir | Component::Normal(_))) {
        return Err(outside());
    }
    relative
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .scan(root.to_path_buf(), |parent, part| {
            parent.push(part);
            Some(parent.clone())
        })
        .map(|candidate| match sofi_io::symlink_metadata(&candidate) {
            Ok(found) => Ok(found.is_symlink().then_some(candidate)),
            Err(source) if source.kind() == ErrorKind::NotFound => Ok(None),
            Err(source) => Err(source),
        })
        .find_map(Result::transpose)
        .transpose()
}

fn place(staged: &StagedFile) -> Result<(), Error> {
    staged.commit().map_err(|source| Error::Write { path: staged.target().to_owned(), source })
}

/// The entry at `path`, or `None` when it does not exist.
fn read_disk_entry(path: &Path) -> Result<Option<DiskEntry>, Error> {
    match super::read::text_bytes(path) {
        Ok(bytes) => {
            Ok(Some(String::from_utf8(bytes).map(DiskEntry::Utf8).unwrap_or(DiskEntry::NonUtf8)))
        }
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read { path: path.to_path_buf(), source }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_under(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        place(&stage_file_under(root, path, bytes)?)
    }

    fn names(dir: &Path) -> Vec<PathBuf> {
        let entries = sofi_io::read_dir(dir).unwrap();
        let names = entries.map(|entry| PathBuf::from(entry.unwrap().file_name()));
        names.collect::<BTreeSet<_>>().into_iter().collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_write_leaves_the_earlier_files_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        sofi_io::fixtures::write(dir.path().join("a.rs"), "old").unwrap();
        sofi_io::fixtures::create_dir(dir.path().join("b.rs")).unwrap();
        let write = BTreeMap::from([
            (PathBuf::from("a.rs"), "new".to_owned()),
            (PathBuf::from("b.rs"), "new".to_owned()),
        ]);
        let result = apply(dir.path(), &write, &BTreeSet::new());
        assert_eq!(
            (
                result.is_err(),
                sofi_io::fixtures::read_to_string(dir.path().join("a.rs")).unwrap(),
                names(dir.path())
            ),
            (true, "old".to_owned(), vec![PathBuf::from("a.rs"), PathBuf::from("b.rs")])
        );
    }

    #[cfg(unix)]
    #[test]
    fn linked_module_paths_are_refused_during_discovery_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        sofi_io::fixtures::create_dir(root.join("sources")).unwrap();
        sofi_io::fixtures::symlink(root.join("sources"), root.join("modules")).unwrap();
        let list = target_disk_entries(root, ["modules".into()], []);
        let remove = apply(root, &BTreeMap::new(), &BTreeSet::from(["modules/old.rs".into()]));
        assert!(matches!(list, Err(Error::Symlink { .. })));
        assert!(matches!(remove, Err(Error::Symlink { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn linked_rust_sources_are_refused_during_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        sofi_io::fixtures::symlink(root.join("absent"), root.join("old.rs")).unwrap();
        let listed = target_disk_entries(root, [PathBuf::new()], []);
        let planned = target_disk_entries(root, [], ["old.rs".into()]);
        assert!(matches!(listed, Err(Error::Symlink { .. })));
        assert!(matches!(planned, Err(Error::Symlink { .. })));
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::directory_link(true, "pkg/run.sh", "pkg")]
    #[case::file_link(false, "run.sh", "run.sh")]
    fn symlink_under_root_is_refused_leaving_outside_untouched(
        #[case] link_dir: bool,
        #[case] write_rel: &str,
        #[case] expected_link_rel: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        let root = dir.path().join("vendor");
        sofi_io::create_dir_all(&outside).unwrap();
        sofi_io::create_dir_all(&root).unwrap();
        let outside_file = outside.join("run.sh");
        sofi_io::fixtures::write(&outside_file, "mine").unwrap();
        let link_target = if link_dir { outside.as_path() } else { outside_file.as_path() };
        sofi_io::fixtures::symlink(link_target, root.join(expected_link_rel)).unwrap();
        let result = write_under(&root, &root.join(write_rel), b"evil");
        assert_eq!(
            result.unwrap_err().to_string(),
            format!(
                "{} is a symbolic link; sofi does not write through it",
                root.join(expected_link_rel).display()
            )
        );
        assert_eq!(sofi_io::fixtures::read_to_string(&outside_file).unwrap(), "mine");
        assert_eq!(names(&outside), [PathBuf::from("run.sh")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_a_link_is_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let root = dir.path().join("vendor");
        sofi_io::fixtures::create_dir(&real).unwrap();
        sofi_io::fixtures::symlink(&real, &root).unwrap();
        write_under(&root, &root.join("a/b.js"), b"new").unwrap();
        assert_eq!(sofi_io::fixtures::read_to_string(real.join("a/b.js")).unwrap(), "new");
    }

    #[test]
    fn non_utf8_files_are_preserved_as_foreign_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        sofi_io::fixtures::create_dir(root.join("ui")).unwrap();
        sofi_io::fixtures::write(root.join("ui/binary.rs"), [0xff, 0xfe]).unwrap();
        sofi_io::fixtures::write(root.join("planned.rs"), [0xff]).unwrap();
        sofi_io::fixtures::write(root.join("ok.rs"), "text").unwrap();

        let entries =
            target_disk_entries(root, ["ui".into()], ["planned.rs".into(), "ok.rs".into()])
                .unwrap();
        assert_eq!(
            entries,
            BTreeMap::from([
                (PathBuf::from("ok.rs"), DiskEntry::Utf8("text".to_owned())),
                (PathBuf::from("planned.rs"), DiskEntry::NonUtf8),
                (PathBuf::from("ui/binary.rs"), DiskEntry::NonUtf8),
            ])
        );
    }

    #[test]
    fn apply_writes_new_paths_and_removes_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let stale = root.join("old.rs");
        sofi_io::fixtures::write(&stale, "old").unwrap();
        let write = BTreeMap::from([(PathBuf::from("out/a.rs"), "text".to_owned())]);
        let remove = BTreeSet::from([PathBuf::from("old.rs")]);
        apply(root, &write, &remove).unwrap();
        assert_eq!(sofi_io::fixtures::read_to_string(root.join("out/a.rs")).unwrap(), "text");
        assert_eq!(sofi_io::symlink_metadata(&stale).unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_files_in_module_dirs_propagate_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        sofi_io::fixtures::create_dir(root.join("ui")).unwrap();
        let unreadable = root.join("ui/secret.rs");
        sofi_io::fixtures::write(&unreadable, "fn secret() {}").unwrap();
        sofi_io::fixtures::chmod(&unreadable, 0o000).unwrap();

        let entries_err = target_disk_entries(root, ["ui".into()], []);
        sofi_io::fixtures::chmod(&unreadable, 0o644).unwrap();

        assert!(matches!(entries_err, Err(Error::Read { .. })));
    }
}
