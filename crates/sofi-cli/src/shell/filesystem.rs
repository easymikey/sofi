//! Read files, compare copies and publish staged project edits.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    io::{self, ErrorKind, Read, Write as _},
    ops::ControlFlow,
    path::Path,
};

use sofi_core::{
    file::{Cause, CopyPair, CopyStatus, Error, File},
    report::Expected,
    secret::Text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathOccupancy {
    Vacant,
    Occupied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) enum FileEditOutcome {
    Unchanged,
    Replaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputMatch {
    Matches,
    Differs,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum FileComparison {
    Match,
    #[default]
    Mismatch,
}

/// Missing means an unoccupied name, not a dangling symbolic link.
pub(in crate::shell) fn verify_project_edit(
    path: &Path,
    expected: Expected,
    original: &File,
) -> Result<(), Error> {
    let matches_expected = match (expected, original) {
        (Expected::Missing, File::Found { .. }) => false,
        (Expected::OriginalRead, File::Found { .. }) => read_file(path)? == *original,
        (Expected::Missing | Expected::OriginalRead, File::Missing { path: original_path }) => {
            is_path_vacant(path)? == PathOccupancy::Vacant && path == original_path
        }
    };
    matches_expected.then_some(()).ok_or_else(|| Error::ConfigChanged { path: path.to_owned() })
}

fn is_path_vacant(path: &Path) -> Result<PathOccupancy, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(PathOccupancy::Occupied),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(PathOccupancy::Vacant),
        Err(error) => Err(Error::Read { path: path.to_owned(), cause: Cause::from(&error) }),
    }
}

/// Stages a project edit under the Sofi lock, then rechecks or creates without clobbering.
pub(in crate::shell) fn replace_project_file(
    original: &File,
    bytes: &[u8],
) -> Result<FileEditOutcome, Error> {
    let (path, resolved) = match original {
        File::Found { path, bytes: original_bytes, .. } if original_bytes == bytes => {
            verify_project_edit(path, Expected::OriginalRead, original)?;
            return Ok(FileEditOutcome::Unchanged);
        }
        File::Found { path, .. } => (path, std::fs::canonicalize(path).ok()),
        File::Missing { path } => (path, None),
    };
    let config_changed = || Error::ConfigChanged { path: path.clone() };
    let write_error =
        |error: io::Error| Error::Write { path: path.clone(), cause: Cause::from(&error) };
    let classify_conflict = |error: io::Error, conflict_kind| {
        (error.kind() == conflict_kind).then(config_changed).unwrap_or_else(|| write_error(error))
    };

    let target = resolved.as_ref().unwrap_or(path);
    let parent =
        target.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(write_error)?;
    let lock_path = target.with_added_extension("sofi-lock");
    // All Sofi writers use the same staging name, including writers through symlinks.
    let staged = tempfile::Builder::new()
        .prefix(lock_path.file_name().unwrap_or_default())
        .rand_bytes(0)
        .make_in(parent, |staging_path| std::fs::File::create_new(staging_path))
        .map_err(|error| match error {
            conflict if conflict.kind() == ErrorKind::AlreadyExists => {
                Error::ConfigLocked { lock: lock_path }
            }
            other => write_error(other),
        })?;
    if let File::Found { .. } = original {
        let metadata = std::fs::metadata(target)
            .map_err(|error| classify_conflict(error, ErrorKind::NotFound))?;
        staged.as_file().set_permissions(metadata.permissions()).map_err(write_error)?;
    }
    staged
        .as_file()
        .write_all(bytes)
        .and_then(|()| staged.as_file().sync_all())
        .map_err(write_error)?;
    match original {
        File::Found { .. } => {
            verify_project_edit(path, Expected::OriginalRead, original)?;
            staged.persist(target).map_err(|error| write_error(error.error))?;
        }
        File::Missing { .. } => {
            staged
                .persist_noclobber(target)
                .map_err(|error| classify_conflict(error.error, ErrorKind::AlreadyExists))?;
        }
    }
    Ok(FileEditOutcome::Replaced)
}

pub(crate) fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(sofi::cli_files::read_text_bytes(path.as_ref())?)
        .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

/// The file at `path` as the plan asks for it; a missing file is an answer,
/// not an error.
pub(crate) fn read_file(path: &Path) -> Result<File, Error> {
    match sofi::cli_files::read_text_bytes(path) {
        Ok(bytes) => Ok(File::Found { path: path.to_owned(), bytes, mode: file_mode(path) }),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Ok(File::Missing { path: path.to_owned() })
        }
        Err(error) => Err(Error::Read { path: path.to_owned(), cause: Cause::from(&error) }),
    }
}

pub(crate) fn reject_output_symlinks(root: &Path, path: &Path) -> Result<(), Error> {
    match sofi::link_under(root, path)
        .map_err(|error| Error::Write { path: path.to_owned(), cause: Cause::from(&error) })?
    {
        Some(link) => Err(Error::Symlink { link }),
        None => Ok(()),
    }
}

/// Rejects links below the output root before reading a vendor bundle.
pub(crate) fn guarded_output_matches(
    root: &Path,
    path: &Path,
    bytes: &[u8],
) -> Result<OutputMatch, Error> {
    reject_output_symlinks(root, path)?;
    output_matches(path, bytes)
}

/// Compares generated bytes without the input size limit or a second full copy.
pub(in crate::shell) fn output_matches(path: &Path, bytes: &[u8]) -> Result<OutputMatch, Error> {
    match sofi::cli_files::unchanged(path, bytes) {
        Ok(true) => Ok(OutputMatch::Matches),
        Ok(false) => Ok(OutputMatch::Differs),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(OutputMatch::Differs),
        Err(error) => Err(Error::Read { path: path.to_owned(), cause: Cause::from(&error) }),
    }
}

/// Compares `pair.from` against `pair.to` without buffering either file in full.
/// A copy keeps the source's permissions, minus group and other write bits.
pub(crate) fn check_copy(pair: &CopyPair) -> Result<CopyStatus, Error> {
    check_copy_with_mode(pair, |mode| mode & 0o755)
}

/// Checks whether the destination has the same bytes and the mode derived from the source.
pub(crate) fn check_copy_with_mode(
    pair: &CopyPair,
    destination_mode: fn(u32) -> u32,
) -> Result<CopyStatus, Error> {
    let (source, source_meta) = open_regular_file(&pair.from)?;
    let source_mode = permission_bits(Some(&source_meta));
    let (destination, destination_meta) = match open_regular_file(&pair.to) {
        Ok(opened) => opened,
        Err(Error::Missing { .. }) => return Ok(CopyStatus::Copy { source_mode }),
        Err(err) => return Err(err),
    };
    let expected_mode = source_mode.map(destination_mode);
    let actual_mode = permission_bits(Some(&destination_meta));
    let mode_and_size_match = expected_mode.is_none_or(|mode| Some(mode) == actual_mode)
        && source_meta.len() == destination_meta.len();
    if mode_and_size_match
        && contents_match(
            FileCursor::new(source, &pair.from),
            FileCursor::new(destination, &pair.to),
        )? == FileComparison::Match
    {
        Ok(CopyStatus::Unchanged)
    } else {
        Ok(CopyStatus::Copy { source_mode })
    }
}

fn open_regular_file(path: &Path) -> Result<(std::fs::File, std::fs::Metadata), Error> {
    let meta = regular_metadata(path)?;
    let file = std::fs::File::open(path)
        .map_err(|err| Error::Read { path: path.to_owned(), cause: Cause::from(&err) })?;
    Ok((file, meta))
}

pub(crate) fn regular_metadata(path: &Path) -> Result<std::fs::Metadata, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => Err(Error::Symlink { link: path.to_owned() }),
        Ok(meta) if meta.is_dir() => {
            Err(Error::Read { path: path.to_owned(), cause: ErrorKind::IsADirectory.into() })
        }
        Ok(meta) if !meta.is_file() => {
            Err(Error::Read { path: path.to_owned(), cause: ErrorKind::InvalidData.into() })
        }
        Ok(meta) => Ok(meta),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            Err(Error::Missing { path: path.to_owned() })
        }
        Err(err) => Err(Error::Read { path: path.to_owned(), cause: Cause::from(&err) }),
    }
}

struct FileCursor<'a> {
    file: std::fs::File,
    path: &'a Path,
    buf: [u8; 16 * 1024],
}

impl<'a> FileCursor<'a> {
    const fn new(file: std::fs::File, path: &'a Path) -> Self {
        Self { file, path, buf: [0_u8; 16 * 1024] }
    }
}

fn stop_step(
    step: Result<ControlFlow<FileComparison>, Error>,
) -> Option<Result<FileComparison, Error>> {
    match step {
        Ok(ControlFlow::Continue(())) => None,
        Ok(ControlFlow::Break(outcome)) => Some(Ok(outcome)),
        Err(err) => Some(Err(err)),
    }
}

fn contents_match(
    mut from: FileCursor<'_>,
    mut to: FileCursor<'_>,
) -> Result<FileComparison, Error> {
    std::iter::repeat_with(|| compare_next_chunk(&mut from, &mut to))
        .find_map(stop_step)
        .unwrap_or(Ok(FileComparison::Match))
}

fn compare_next_chunk(
    from: &mut FileCursor<'_>,
    to: &mut FileCursor<'_>,
) -> Result<ControlFlow<FileComparison>, Error> {
    let read_len = from
        .file
        .read(&mut from.buf)
        .map_err(|err| Error::Read { path: from.path.to_owned(), cause: Cause::from(&err) })?;
    let Some(from_slice) = from.buf.get(..read_len) else {
        return Ok(ControlFlow::Break(FileComparison::Mismatch));
    };
    compare_chunk(to, from_slice)
}

fn compare_chunk(
    to: &mut FileCursor<'_>,
    from_slice: &[u8],
) -> Result<ControlFlow<FileComparison>, Error> {
    if from_slice.is_empty() {
        let bytes_read = to
            .file
            .read(&mut to.buf)
            .map_err(|err| Error::Read { path: to.path.to_owned(), cause: Cause::from(&err) })?;
        let comparison = match bytes_read {
            0 => FileComparison::Match,
            _ => FileComparison::Mismatch,
        };
        return Ok(ControlFlow::Break(comparison));
    }
    let Some(to_slice) = to.buf.get_mut(..from_slice.len()) else {
        return Ok(ControlFlow::Break(FileComparison::Mismatch));
    };
    match to.file.read_exact(to_slice) {
        Ok(()) if from_slice == to_slice => Ok(ControlFlow::Continue(())),
        Ok(()) => Ok(ControlFlow::Break(FileComparison::Mismatch)),
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => {
            Ok(ControlFlow::Break(FileComparison::Mismatch))
        }
        Err(err) => Err(Error::Read { path: to.path.to_owned(), cause: Cause::from(&err) }),
    }
}

/// The Unix permission bits, absent when metadata or Unix modes are unavailable.
fn permission_bits(meta: Option<&std::fs::Metadata>) -> Option<u32> {
    #[cfg(unix)]
    {
        meta.map(|file| file.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _: Option<&std::fs::Metadata> = meta;
        None
    }
}

/// The Unix permission bits of `path`; none on a system without them.
fn file_mode(path: &Path) -> Option<u32> {
    permission_bits(std::fs::metadata(path).ok().as_ref())
}

/// Gives `path` the permission bits `mode`, where the system has them.
#[cfg(unix)]
pub(crate) fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Gives `path` the permission bits `mode`, where the system has them.
#[cfg(not(unix))]
pub(crate) const fn chmod(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// The text of the `.npmrc` in `dir`; a missing file is an empty one.
fn read_npmrc_or_empty(dir: &Path) -> Result<String, Error> {
    let path = dir.join(".npmrc");
    match read_text(&path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(Error::Read { path, cause: Cause::from(&error) }),
    }
}

/// The `.npmrc` of the project in `dir` over the one of the home directory,
/// with the environment values the plan needs to resolve active settings.
pub(crate) fn read_merged_npmrc(dir: &Path) -> Result<Text, Error> {
    let home_npmrc = std::env::var_os("HOME")
        .map(|home| read_npmrc_or_empty(Path::new(&home)))
        .transpose()?
        .unwrap_or_default();
    let text = format!("{home_npmrc}\n{}", read_npmrc_or_empty(dir)?);
    let named_registry_vars = std::env::vars().filter(|(key, value)| {
        let is_named_cred = key.starts_with("SOFI_REGISTRIES_")
            && (key.ends_with("_TOKEN") || key.ends_with("_AUTH"));
        is_named_cred && !value.trim().is_empty()
    });
    Ok(Text::with_env(text, |name| std::env::var(name).ok())
        .with_variables(named_registry_vars.map(|(key, value)| (key, value.trim().to_owned()))))
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    use sofi_core::file::{Cause, Error};
    #[cfg(unix)]
    use sofi_core::file::{CopyPair, CopyStatus};

    use crate::shell::filesystem::{FileEditOutcome, read_file, replace_project_file};
    #[cfg(unix)]
    use crate::shell::{
        chain,
        filesystem::{check_copy, chmod, read_npmrc_or_empty},
    };

    #[test]
    fn two_writers_that_read_a_missing_config_preserve_the_first_creation() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("sofi.toml");
        let missing = read_file(&path).unwrap();

        assert_eq!(replace_project_file(&missing, b"# first\n"), Ok(FileEditOutcome::Replaced));
        assert_eq!(
            replace_project_file(&missing, b"# second\n"),
            Err(Error::ConfigChanged { path: path.clone() })
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"# first\n");
        let current = read_file(&path).unwrap();
        assert_eq!(replace_project_file(&current, b"# first\n"), Ok(FileEditOutcome::Unchanged));
    }

    #[rstest::rstest]
    #[case::noop(b"old")]
    #[case::rewrite(b"new")]
    fn stale_bytes_reject_an_edit_without_leaving_a_lock(#[case] bytes: &[u8]) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sofi.toml");
        std::fs::write(&path, "old").unwrap();
        let original = read_file(&path).unwrap();
        std::fs::write(&path, "now").unwrap();
        assert_eq!(
            replace_project_file(&original, bytes),
            Err(Error::ConfigChanged { path: path.clone() })
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"now");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_rewrite_replaces_the_file_whole_and_keeps_its_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".npmrc");
        std::fs::write(&path, "//h/:_authToken=secret\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            replace_project_file(&read_file(&path).unwrap(), b"registry=https://h/\n"),
            Ok(FileEditOutcome::Replaced)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "registry=https://h/\n");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_rewrite_keeps_a_symlinked_file_and_a_tmp_file_of_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        let link = dir.path().join("sofi.toml");
        std::fs::write(&real, "old").unwrap();
        std::fs::write(dir.path().join("real.toml.tmp"), "mine").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(
            replace_project_file(&read_file(&link).unwrap(), b"new"),
            Ok(FileEditOutcome::Replaced)
        );
        assert_eq!(
            (
                std::fs::read_to_string(&real).unwrap(),
                std::fs::read_to_string(dir.path().join("real.toml.tmp")).unwrap(),
                std::fs::symlink_metadata(&link).unwrap().is_symlink(),
            ),
            ("new".to_owned(), "mine".to_owned(), true)
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_npmrc_that_cannot_be_read_names_its_path_then_the_os_text() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".npmrc")).unwrap();
        let error = read_npmrc_or_empty(dir.path()).err().ok_or("a directory was read").unwrap();
        assert_eq!(
            chain(&error),
            [
                format!("cannot read {}", dir.path().join(".npmrc").display()),
                "Is a directory (os error 21)".to_owned()
            ]
        );
    }

    #[test]
    fn cli_rejects_oversized_package_metadata() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.as_file().set_len(64 * 1024 * 1024 + 1).unwrap();
        assert!(matches!(read_file(tmp.path()), Err(Error::Read { path, cause })
            if path == tmp.path() && cause == Cause::from(ErrorKind::FileTooLarge)));
    }

    #[cfg(unix)]
    #[test]
    fn check_copy_distinguishes_unchanged_modified_mode_changes_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("src.js");
        let to = dir.path().join("dst.js");
        let large: Vec<u8> = (0..40_000_usize).map(|i| u8::try_from(i % 251).unwrap()).collect();

        std::fs::write(&from, &large).unwrap();
        chmod(&from, 0o777).unwrap();
        let pair = CopyPair { from: from.clone(), to: to.clone() };

        assert_eq!(check_copy(&pair), Ok(CopyStatus::Copy { source_mode: Some(0o777) }));

        std::fs::write(&to, &large).unwrap();
        chmod(&to, 0o755).unwrap();
        assert_eq!(check_copy(&pair), Ok(CopyStatus::Unchanged));

        let mut modified = large.clone();
        *modified.last_mut().unwrap() ^= 0xff;
        std::fs::write(&to, &modified).unwrap();
        assert_eq!(check_copy(&pair), Ok(CopyStatus::Copy { source_mode: Some(0o777) }));

        std::fs::write(&to, &large).unwrap();
        chmod(&to, 0o644).unwrap();
        assert_eq!(check_copy(&pair), Ok(CopyStatus::Copy { source_mode: Some(0o777) }));

        std::fs::remove_file(&to).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside.js"), &to).unwrap();
        assert_eq!(check_copy(&pair), Err(Error::Symlink { link: to.clone() }));

        let symlink_src = dir.path().join("link-src.js");
        std::os::unix::fs::symlink(&from, &symlink_src).unwrap();
        assert_eq!(
            check_copy(&CopyPair { from: symlink_src.clone(), to }),
            Err(Error::Symlink { link: symlink_src })
        );
    }
}
