//! The shell: every write of the files sofi touches, and the read of the target
//! they replace. The pure core gets text in and gives text out; see
//! `plan::placement` for what this module carries out.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{ErrorKind, Write as _},
    path::{Path, PathBuf},
};

use crate::{
    Error,
    plan::placement::{OnDisk, Placed},
};

/// What `root` holds at the files and module directories of `placed`: the
/// text of each file a placement writes that exists, and of every `.rs` file
/// in a module directory (empty for a file that is not text).
pub(crate) fn read_target(root: &Path, placed: &[Placed]) -> Result<OnDisk, Error> {
    let listed = placed
        .iter()
        .filter_map(|placed| placed.dir(root))
        .map(|dir| list_rs(&dir))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            (path, text)
        });
    let planned = placed
        .iter()
        .flat_map(|placed| placed.paths(root))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|path| Ok((read_existing(&path)?, path)))
        .collect::<Result<Vec<_>, Error>>()?
        .into_iter()
        .filter_map(|(text, path)| Some((path, text?)));
    Ok(listed.chain(planned).collect())
}

/// The `.rs` files directly in `dir`; none when it does not exist.
fn list_rs(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            entries.map(|entry| Ok(entry?.path())).collect::<Result<Vec<_>, std::io::Error>>()
        }
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(source),
    }
    .map(|paths| {
        paths.into_iter().filter(|path| path.extension().is_some_and(|ext| ext == "rs")).collect()
    })
    .map_err(|source| Error::Read { path: dir.to_path_buf(), source })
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
    let (indexes, others): (Vec<_>, Vec<_>) = write
        .iter()
        .map(|(path, text)| staged_under(root, &root.join(path), text.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .partition(|staged| staged.target.file_name().is_some_and(|name| name == "mod.rs"));
    others.into_iter().chain(indexes).try_for_each(Staged::place)?;
    remove.iter().map(|path| root.join(path)).try_for_each(|path| {
        std::fs::remove_file(&path).map_err(|source| Error::Write { path, source })
    })
}

/// Writes `bytes` to `path` through a temporary file beside it and a rename,
/// so an interrupted write leaves the old file whole; its permissions stay.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// let path = dir.path().join("a.txt");
/// sofi::__private::replace_file(&path, b"text")?;
/// assert_eq!(std::fs::read_to_string(&path)?, "text");
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// The file is as it was when the temporary file cannot be written or moved,
/// or when `path` is a directory.
pub fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    Staged::new(path, bytes)?.commit()
}

/// Writes `bytes` to `path`, a file below the generated directory `root`,
/// creating the directories, as [`replace_file`] does; a symbolic link at
/// `path` or at a directory between `root` and `path` is refused, so nothing
/// outside `root` is touched. `root` itself may be a link.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// let path = dir.path().join("out/a.rs");
/// sofi::__private::write_under(dir.path(), &path, b"text")?;
/// assert_eq!(std::fs::read_to_string(&path)?, "text");
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`Error::Symlink`] names the link; [`Error::Write`] is any other failure.
pub fn write_under(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), Error> {
    staged_under(root, path, bytes)?.place()
}

/// `bytes` written beside `path`, after the links between `root` and `path`
/// are refused and its directories are made.
fn staged_under(root: &Path, path: &Path, bytes: &[u8]) -> Result<Staged, Error> {
    let failed = |source| Error::Write { path: path.to_path_buf(), source };
    link_under(root, path)
        .map_err(failed)?
        .map(|link| Err(Error::Symlink { link }))
        .unwrap_or(Ok(()))?;
    path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).map_err(failed)?;
    Staged::new(path, bytes).map_err(failed)
}

/// The first symbolic link at `path` or at a directory of it below `root`, if
/// there is one; `root` itself may be a link.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// assert_eq!(sofi::__private::link_under(dir.path(), &dir.path().join("out/a.rs"))?, None);
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// A directory between `root` and `path` that cannot be inspected.
pub fn link_under(root: &Path, path: &Path) -> std::io::Result<Option<PathBuf>> {
    path.strip_prefix(root)
        .unwrap_or(path)
        .ancestors()
        .filter(|part| !part.as_os_str().is_empty())
        .map(|part| root.join(part))
        .map(|candidate| match std::fs::symlink_metadata(&candidate) {
            Ok(found) => Ok(found.is_symlink().then_some(candidate)),
            Err(source) if source.kind() == ErrorKind::NotFound => Ok(None),
            Err(source) => Err(source),
        })
        .find_map(Result::transpose)
        .transpose()
}

/// A file written whole beside its `target`, not yet in place; dropping it
/// removes the temporary file.
struct Staged {
    temporary: PathBuf,
    target: PathBuf,
}

impl Staged {
    /// `bytes` in a new file beside `target`, with the permissions of `target`.
    fn new(target: &Path, bytes: &[u8]) -> std::io::Result<Self> {
        let old = std::fs::metadata(target).ok();
        let refused = std::io::Error::new(ErrorKind::IsADirectory, "the target is a directory");
        old.as_ref()
            .is_some_and(std::fs::Metadata::is_dir)
            .then_some(refused)
            .map(Err)
            .unwrap_or(Ok(()))?;
        let (file, temporary) = create_temporary(target)?;
        let staged = Self { temporary, target: target.to_path_buf() };
        // Set before the text goes in, so a token is never readable by others.
        old.map(|old| file.set_permissions(old.permissions())).unwrap_or(Ok(()))?;
        (&file).write_all(bytes)?;
        file.sync_all()?;
        Ok(staged)
    }

    /// Moves the file into place.
    fn commit(&self) -> std::io::Result<()> {
        std::fs::rename(&self.temporary, &self.target)
    }

    /// [`commit`](Self::commit), as the error of writing the target.
    fn place(self) -> Result<(), Error> {
        self.commit().map_err(|source| Error::Write { path: self.target.clone(), source })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Gone already once it was renamed.
        drop(std::fs::remove_file(&self.temporary));
    }
}

/// A new file beside `target` under a name no other file has: `create_new`
/// fails on a taken one, so a file of the user or of a concurrent run stays.
fn create_temporary(target: &Path) -> std::io::Result<(File, PathBuf)> {
    let name = target.file_name().unwrap_or_default();
    (0..=u32::MAX)
        .map(|attempt| {
            let suffix = format!(".{}.{attempt}.tmp", std::process::id());
            target.with_file_name(
                [OsStr::new("."), name, OsStr::new(&suffix)].into_iter().collect::<OsString>(),
            )
        })
        .map(|temporary| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map(|file| (file, temporary))
        })
        .find(|opened| !matches!(opened, Err(error) if error.kind() == ErrorKind::AlreadyExists))
        .unwrap_or_else(|| Err(std::io::Error::other("no free name for a temporary file")))
}

/// The text of `path`, or `None` when it does not exist.
fn read_existing(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read { path: path.to_path_buf(), source }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).unwrap();
        let names = entries.map(|entry| PathBuf::from(entry.unwrap().file_name()));
        names.collect::<BTreeSet<_>>().into_iter().collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_write_leaves_the_earlier_files_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "old").unwrap();
        std::fs::create_dir(dir.path().join("b.rs")).unwrap();
        let write = BTreeMap::from([
            (PathBuf::from("a.rs"), "new".to_owned()),
            (PathBuf::from("b.rs"), "new".to_owned()),
        ]);
        let result = apply(dir.path(), &write, &BTreeSet::new());
        assert_eq!(
            (
                result.is_err(),
                std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
                names(dir.path())
            ),
            (true, "old".to_owned(), vec![PathBuf::from("a.rs"), PathBuf::from("b.rs")])
        );
    }

    #[test]
    fn a_file_of_the_user_beside_the_target_survives() {
        let dir = tempfile::tempdir().unwrap();
        let taken = format!(".a.rs.{}.0.tmp", std::process::id());
        std::fs::write(dir.path().join("a.rs.tmp"), "mine").unwrap();
        std::fs::write(dir.path().join(&taken), "taken").unwrap();
        replace_file(&dir.path().join("a.rs"), b"new").unwrap();
        assert_eq!(
            (
                std::fs::read_to_string(dir.path().join("a.rs.tmp")).unwrap(),
                std::fs::read_to_string(dir.path().join(&taken)).unwrap(),
                std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
                names(dir.path()).len(),
            ),
            ("mine".to_owned(), "taken".to_owned(), "new".to_owned(), 3)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_permissions_of_the_old_file_stay() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        replace_file(&path, b"new").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o750);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_link_under_the_root_is_refused_and_the_outside_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        let root = dir.path().join("vendor");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(outside.join("run.sh"), "mine").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("pkg")).unwrap();
        let result = write_under(&root, &root.join("pkg/run.sh"), b"evil");
        assert_eq!(
            result.unwrap_err().to_string(),
            format!(
                "{} is a symbolic link; sofi does not write through it",
                root.join("pkg").display()
            )
        );
        assert_eq!(std::fs::read_to_string(outside.join("run.sh")).unwrap(), "mine");
        assert_eq!(names(&outside), [PathBuf::from("run.sh")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_link_under_the_root_is_refused_and_the_outside_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vendor");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.path().join(".bashrc"), "mine").unwrap();
        std::os::unix::fs::symlink(dir.path().join(".bashrc"), root.join("run.sh")).unwrap();
        let result = write_under(&root, &root.join("run.sh"), b"evil");
        assert_eq!(
            result.unwrap_err().to_string(),
            format!(
                "{} is a symbolic link; sofi does not write through it",
                root.join("run.sh").display()
            )
        );
        assert_eq!(std::fs::read_to_string(dir.path().join(".bashrc")).unwrap(), "mine");
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_a_link_is_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let root = dir.path().join("vendor");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &root).unwrap();
        write_under(&root, &root.join("a/b.js"), b"new").unwrap();
        assert_eq!(std::fs::read_to_string(real.join("a/b.js")).unwrap(), "new");
    }
}
