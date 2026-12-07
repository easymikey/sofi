//! The shell: every write of the files sofi touches, and the read of the target
//! they replace. The pure core gets text in and gives text out; see
//! `plan::placement` for what this module carries out.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{ErrorKind, Write as _},
    path::{Component, Path, PathBuf},
};

use sofi_types::reconcile::DiskEntry;

use crate::Error;

/// Returns a handle to standard output for build script directives.
pub(crate) fn stdout() -> std::io::Stdout {
    std::io::stdout()
}

/// The Cargo watch for a missing config or preferred declaration with a fallback.
/// Other missing inputs retain their original retry policy.
///
/// # Errors
/// Returns the filesystem error if a watch directory cannot be prepared.
///
/// # Examples
///
/// ```
/// # fn main() -> std::io::Result<()> {
/// let project = tempfile::tempdir()?;
/// let build = tempfile::tempdir()?;
/// let watch = sofi::__private::absent_watch_path(&project.path().join("sofi.toml"), build.path())?;
/// assert_eq!(watch, project.path().canonicalize()?);
/// # Ok(())
/// # }
/// ```
pub fn absent_watch_path(path: &Path, out: &Path) -> std::io::Result<PathBuf> {
    use std::{
        fs,
        hash::{DefaultHasher, Hash as _, Hasher as _},
    };
    let preferred = matches!(path.extension().and_then(|ext| ext.to_str()), Some("mts" | "cts"))
        && fs::metadata(path.with_extension("ts")).is_ok_and(|meta| meta.is_file());
    if !preferred && !path.ends_with("sofi.toml") {
        return Ok(path.into());
    }
    let target = std::path::absolute(path)?;
    let parent = fs::canonicalize(target.parent().ok_or(ErrorKind::InvalidInput)?)?;
    // Missing files always dirty a build; a directory also tracks newly created entries.
    if !fs::canonicalize(out)?.starts_with(&parent) {
        return Ok(parent);
    }
    // Watching the parent here would recursively watch Cargo's own writes. Give Cargo
    // a directory with just a link: empty while missing, then the target file's mtime.
    let mut hash = DefaultHasher::new();
    target.hash(&mut hash);
    let dir = out.join(format!(".sofi-watch-{:016x}", hash.finish()));
    if watch_dir_matches(&dir, &target) {
        return Ok(dir);
    }
    let staging = tempfile::tempdir_in(out)?;
    prepare_watch(staging.path(), &target)?;
    match fs::rename(staging.path(), &dir) {
        Ok(()) => {
            drop(staging.keep());
            Ok(dir)
        }
        Err(err)
            if matches!(err.kind(), ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty)
                && watch_dir_matches(&dir, &target) =>
        {
            Ok(dir)
        }
        Err(err) => Err(err),
    }
}

fn watch_dir_matches(dir: &Path, target: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
        && std::fs::read_link(dir.join("input")).is_ok_and(|link| link == target)
}

// Creating the link is not itself a change to the input.
#[cfg(unix)]
fn prepare_watch(dir: &Path, target: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, dir.join("input"))?;
    File::open(dir)?.set_modified(std::time::UNIX_EPOCH)
}

#[cfg(windows)]
fn prepare_watch(dir: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;
    std::os::windows::fs::symlink_file(target, dir.join("input")).map_err(|err| {
        std::io::Error::new(
            err.kind(),
            format!(
                "cannot watch {}: {err}; enable file symlinks or use an external CARGO_TARGET_DIR",
                target.display()
            ),
        )
    })?;
    // FILE_WRITE_ATTRIBUTES and FILE_FLAG_BACKUP_SEMANTICS for a directory handle.
    OpenOptions::new()
        .access_mode(0x100)
        .custom_flags(0x0200_0000)
        .open(dir)?
        .set_modified(std::time::UNIX_EPOCH)
}

#[cfg(not(any(unix, windows)))]
fn prepare_watch(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(ErrorKind::Unsupported, "use an external CARGO_TARGET_DIR"))
}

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

/// Reads existing planned files and Rust sources in module directories, keyed by path under `root`.
///
/// Non-UTF-8 files are represented as empty strings (which never carry the generated header) so
/// callers treat them as foreign files rather than overwriting or removing them.
///
/// # Errors
///
/// Returns an error if a path crosses a symbolic link below `root`, a directory cannot be
/// listed, or an existing file cannot be read.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// std::fs::write(dir.path().join("a.rs"), "text")?;
/// let files = sofi::__private::target_files(dir.path(), [], ["a.rs".into()])?;
/// assert_eq!(files.get(std::path::Path::new("a.rs")).map(String::as_str), Some("text"));
/// # Ok(())
/// # }
/// ```
pub fn target_files(
    root: &Path,
    dirs: impl IntoIterator<Item = PathBuf>,
    planned: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeMap<PathBuf, String>, Error> {
    Ok(target_disk_entries(root, dirs, planned)?
        .into_iter()
        .map(|(path, entry)| {
            let text = match entry {
                DiskEntry::Utf8(text) => text,
                DiskEntry::NonUtf8 => String::new(),
            };
            (path, text)
        })
        .collect())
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
    match std::fs::read_dir(&full) {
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
        .partition(|staged| staged.target.file_name().is_some_and(|name| name == "mod.rs"));
    other_files.into_iter().chain(module_roots).try_for_each(StagedFile::place)?;
    remove.iter().try_for_each(|path| remove_under(root, &root.join(path)))
}

/// Removes a stale generated file after checking its path under `root`.
///
/// # Errors
///
/// Returns an error if the path crosses a symbolic link below `root` or the file cannot be removed.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// let path = dir.path().join("old.rs");
/// std::fs::write(&path, "old")?;
/// sofi::__private::remove_under(dir.path(), &path)?;
/// assert!(!path.exists());
/// # Ok(())
/// # }
/// ```
pub fn remove_under(root: &Path, path: &Path) -> Result<(), Error> {
    check_write(root, path)?;
    std::fs::remove_file(path).map_err(|source| Error::Write { path: path.to_owned(), source })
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
    StagedFile::new(path, bytes)?.commit()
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
    stage_file_under(root, path, bytes)?.place()
}

/// `bytes` written beside `path`, after the links between `root` and `path`
/// are refused and its directories are made.
fn stage_file_under(root: &Path, path: &Path, bytes: &[u8]) -> Result<StagedFile, Error> {
    let failed = |source| Error::Write { path: path.to_path_buf(), source };
    check_write(root, path)?;
    path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).map_err(failed)?;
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
/// assert_eq!(sofi::__private::link_under(dir.path(), &dir.path().join("out/a.rs"))?, None);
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
struct StagedFile {
    temporary: PathBuf,
    target: PathBuf,
}

impl StagedFile {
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

impl Drop for StagedFile {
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

/// The entry at `path`, or `None` when it does not exist.
fn read_disk_entry(path: &Path) -> Result<Option<DiskEntry>, Error> {
    match std::fs::read(path) {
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
    fn linked_module_paths_are_refused_during_discovery_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("sources")).unwrap();
        std::os::unix::fs::symlink(root.join("sources"), root.join("modules")).unwrap();
        let list = target_files(root, ["modules".into()], []);
        let remove = apply(root, &BTreeMap::new(), &BTreeSet::from(["modules/old.rs".into()]));
        assert!(matches!(list, Err(Error::Symlink { .. })));
        assert!(matches!(remove, Err(Error::Symlink { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn linked_rust_sources_are_refused_during_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::os::unix::fs::symlink(root.join("absent"), root.join("old.rs")).unwrap();
        let listed = target_files(root, [PathBuf::new()], []);
        let planned = target_files(root, [], ["old.rs".into()]);
        assert!(matches!(listed, Err(Error::Symlink { .. })));
        assert!(matches!(planned, Err(Error::Symlink { .. })));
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

    #[test]
    fn non_utf8_files_are_preserved_as_foreign_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("ui")).unwrap();
        std::fs::write(root.join("ui/binary.rs"), [0xff, 0xfe]).unwrap();
        std::fs::write(root.join("planned.rs"), [0xff]).unwrap();

        let entries = target_disk_entries(root, ["ui".into()], ["planned.rs".into()]).unwrap();
        assert_eq!(
            entries,
            BTreeMap::from([
                (PathBuf::from("planned.rs"), DiskEntry::NonUtf8),
                (PathBuf::from("ui/binary.rs"), DiskEntry::NonUtf8),
            ])
        );

        let files = target_files(root, ["ui".into()], ["planned.rs".into()]).unwrap();
        assert_eq!(
            files,
            BTreeMap::from([
                (PathBuf::from("planned.rs"), String::new()),
                (PathBuf::from("ui/binary.rs"), String::new()),
            ])
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_files_in_module_dirs_propagate_read_errors() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("ui")).unwrap();
        let unreadable = root.join("ui/secret.rs");
        std::fs::write(&unreadable, "fn secret() {}").unwrap();
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();

        let entries_err = target_disk_entries(root, ["ui".into()], []);
        let files_err = target_files(root, ["ui".into()], []);
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644)).unwrap();

        assert!(matches!(entries_err, Err(Error::Read { .. })));
        assert!(matches!(files_err, Err(Error::Read { .. })));
    }

    fn spawn_watches<'scope>(
        scope: &'scope std::thread::Scope<'scope, '_>,
        missing: &'scope Path,
        out: &'scope Path,
    ) -> Vec<PathBuf> {
        (0..4)
            .map(|_| scope.spawn(|| absent_watch_path(missing, out)))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().unwrap().unwrap())
            .collect()
    }

    #[test]
    fn concurrent_absent_watch_path_calls_succeed_inside_target_parent() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("target");
        std::fs::create_dir(&out).unwrap();
        let missing = dir.path().join("sofi.toml");

        let paths = std::thread::scope(|scope| spawn_watches(scope, &missing, &out));
        assert!(paths.iter().all(|path| path == &paths[0]));
        assert!(watch_dir_matches(&paths[0], &std::path::absolute(&missing).unwrap()));
    }
}
