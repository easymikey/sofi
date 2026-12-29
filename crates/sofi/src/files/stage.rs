#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions, Permissions},
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use graviola::hashing::sha2::Sha256Context;

/// Records the contents observed during planning without retaining the file or its text.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// let original = sofi::cli_files::OutputSnapshot::from(b"".as_slice());
/// original.verify(file.path())?;
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputSnapshot {
    /// No directory entry existed at this path.
    Missing,
    /// SHA-256 of a regular file, including an empty one.
    Present([u8; 32]),
}

impl From<&[u8]> for OutputSnapshot {
    fn from(bytes: &[u8]) -> Self {
        let mut hash = Sha256Context::new();
        hash.update(bytes);
        Self::Present(hash.finish())
    }
}

impl OutputSnapshot {
    pub(in crate::files) fn capture(path: &Path) -> io::Result<Self> {
        inspect_target(path, None).map(|(snapshot, _)| snapshot)
    }

    /// Checks the current directory entry against this snapshot without reserving the path.
    /// The check and any subsequent rename or removal are separate operations.
    ///
    /// # Errors
    /// Returns [`ErrorKind::AlreadyExists`] on a conflict or the inspection error.
    ///
    /// # Examples
    /// ```
    /// let dir = tempfile::tempdir()?;
    /// sofi::cli_files::OutputSnapshot::Missing.verify(&dir.path().join("out.rs"))?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn verify(self, path: &Path) -> io::Result<()> {
        inspect_target(path, Some(self)).map(drop)
    }
}

pub(crate) fn hash_reader(input: impl io::Read) -> io::Result<[u8; 32]> {
    use std::io::BufRead as _;
    let mut reader = io::BufReader::new(input);
    let mut hash = Sha256Context::new();
    while let chunk @ [_, ..] = reader.fill_buf()? {
        hash.update(chunk);
        let len = chunk.len();
        reader.consume(len);
    }
    Ok(hash.finish())
}

fn inspect_target(
    path: &Path,
    expected: Option<OutputSnapshot>,
) -> io::Result<(OutputSnapshot, Option<Permissions>)> {
    // Preserve target metadata errors on initial staging, but never accept a substituted link.
    let metadata = match expected {
        None => fs::metadata(path),
        Some(_) => fs::symlink_metadata(path),
    };
    let (observed, permissions) = match metadata {
        Err(error) if error.kind() == ErrorKind::NotFound => (OutputSnapshot::Missing, None),
        Err(error) => return Err(error),
        Ok(_) if expected == Some(OutputSnapshot::Missing) => return Err(snapshot_mismatch()),
        Ok(meta) if meta.is_dir() => return Err(ErrorKind::IsADirectory.into()),
        Ok(meta) if meta.is_file() => {
            (OutputSnapshot::Present(hash_reader(File::open(path)?)?), Some(meta.permissions()))
        }
        Ok(_) => return Err(ErrorKind::InvalidData.into()),
    };
    expected
        .is_none_or(|original| original == observed)
        .then_some((observed, permissions))
        .ok_or_else(snapshot_mismatch)
}

fn snapshot_mismatch() -> io::Error {
    io::Error::new(ErrorKind::AlreadyExists, "output changed since it was checked")
}

/// Stages a file beside its target and cleans up uncommitted writes on drop.
#[derive(Debug)]
pub(crate) struct StagedFile {
    temporary: PathBuf,
    target: PathBuf,
    original: OutputSnapshot,
    pending: AtomicBool,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl StagedFile {
    /// Stages `bytes` against the current contents and permissions of `target`.
    ///
    /// # Errors
    /// Returns an error when reading the target, staging, copying permissions or syncing fails.
    #[cfg(test)]
    pub(crate) fn new(target: &Path, bytes: &[u8]) -> io::Result<Self> {
        Self::stage(target, bytes, None)
    }

    /// Stages `bytes` only if `target` still matches the plan's `original` snapshot.
    ///
    /// # Errors
    /// Returns [`ErrorKind::AlreadyExists`] on a conflict or any error from [`Self::new`].
    pub(crate) fn new_if_unchanged(
        target: &Path,
        bytes: &[u8],
        original: OutputSnapshot,
    ) -> io::Result<Self> {
        Self::stage(target, bytes, Some(original))
    }

    fn stage(target: &Path, bytes: &[u8], expected: Option<OutputSnapshot>) -> io::Result<Self> {
        let (original, permissions) = inspect_target(target, expected)?;
        let (file, temporary) = create_temporary_sibling(target)?;
        #[cfg(unix)]
        let metadata = file.metadata().inspect_err(|_| drop(fs::remove_file(&temporary)))?;
        let staged = Self {
            temporary,
            target: target.to_path_buf(),
            original,
            pending: AtomicBool::new(true),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        };
        // Set before the text goes in, so a token is never readable by others.
        permissions.map(|mode| file.set_permissions(mode)).unwrap_or(Ok(()))?;
        (&file).write_all(bytes)?;
        file.sync_all()?;
        Ok(staged)
    }

    /// Rechecks the destination, then renames the staged file into place once.
    /// Another writer can still race the rename after the check. Failures can be retried.
    ///
    /// # Errors
    /// Returns the inspection or rename error, or [`ErrorKind::AlreadyExists`] if the target
    /// changed or another commit is in progress or has succeeded.
    pub(crate) fn commit(&self) -> io::Result<()> {
        // Claim this staged file once: another writer may reuse its temporary name after rename.
        self.pending
            .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| io::Error::new(ErrorKind::AlreadyExists, "commit already started"))?;
        self.pending_file()
            .and_then(|temporary| self.original.verify(&self.target).map(|()| temporary))
            .and_then(|temporary| fs::rename(temporary, &self.target))
            .inspect_err(|_| self.pending.store(true, Ordering::Release))
    }

    // A substituted link or redirected parent can also make cleanup destructive.
    // Unix compares device and inode. Elsewhere a regular file substituted at
    // this path can be published or deleted. Windows file IDs require unstable
    // `windows_by_handle` on our MSRV; timestamps and size are not identity.
    // As with the target check, this does not exclude a race after inspection.
    fn pending_file(&self) -> io::Result<&Path> {
        let metadata = fs::symlink_metadata(&self.temporary)?;
        let matches = metadata.is_file();
        #[cfg(unix)]
        let matches = matches && self.identity == (metadata.dev(), metadata.ino());
        matches.then_some(self.temporary.as_path()).ok_or_else(snapshot_mismatch)
    }

    /// Returns the destination of this write.
    #[must_use]
    pub(crate) fn target(&self) -> &Path {
        &self.target
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        drop(self.pending.get_mut().then(|| self.pending_file().and_then(fs::remove_file)));
    }
}

/// A new file beside `target` under a name no other file has: `create_new`
/// fails on a taken one, so a file of the user or of a concurrent run stays.
fn create_temporary_sibling(target: &Path) -> io::Result<(File, PathBuf)> {
    let name = target.file_name().unwrap_or_default();
    (0..=u32::MAX)
        .map(|attempt| {
            let suffix = format!(".{attempt}.tmp");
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
        .unwrap_or_else(|| Err(io::Error::other("no free name for a temporary file")))
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    use crate::files::stage::StagedFile;

    #[test]
    fn stale_plan_does_not_replace_a_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.rs");
        let staged = StagedFile::new(&path, b"planned").unwrap();
        std::fs::write(&path, b"mine").unwrap();
        let result = staged.commit();
        drop(staged);
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn stale_plan_does_not_replace_an_edited_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.rs");
        std::fs::write(&path, b"orig").unwrap();
        let staged = StagedFile::new(&path, b"planned").unwrap();
        std::fs::write(&path, b"mine").unwrap();
        let result = staged.commit();
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
        std::fs::write(&path, b"orig").unwrap();
        staged.commit().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"planned");
    }

    #[test]
    fn pending_writes_to_one_destination_keep_their_own_contents() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.rs");
        let first = StagedFile::new(&target, b"first").unwrap();
        let second = StagedFile::new(&target, b"second").unwrap();
        first.commit().unwrap();
        assert_eq!(second.commit().unwrap_err().kind(), ErrorKind::AlreadyExists);
        drop(second);
        assert_eq!(std::fs::read(target).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn dropping_a_committed_write_leaves_the_next_write_intact() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.rs");
        let first = StagedFile::new(&target, b"first").unwrap();
        first.commit().unwrap();
        let next = StagedFile::new(&target, b"next").unwrap();
        drop(first);
        next.commit().unwrap();
        assert_eq!(std::fs::read(target).unwrap(), b"next");
    }

    #[test]
    fn a_second_commit_cannot_publish_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.rs");
        let first = StagedFile::new(&target, b"first").unwrap();
        first.commit().unwrap();
        let next = StagedFile::new(&target, b"next").unwrap();
        assert_eq!(first.commit().unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        next.commit().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn staging_preserves_target_metadata_errors() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.rs");
        std::os::unix::fs::symlink("out.rs", &target).unwrap();
        let error = std::fs::metadata(&target).unwrap_err();
        let failed = StagedFile::new(&target, b"new").unwrap_err();
        assert_eq!(failed.raw_os_error(), error.raw_os_error());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_commit_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.rs");
        let staged = StagedFile::new(&target, b"retry").unwrap();
        std::fs::create_dir(&target).unwrap();
        staged.commit().unwrap_err();
        std::fs::rename(&target, dir.path().join("blocker")).unwrap();
        staged.commit().unwrap();
        assert_eq!(std::fs::read(target).unwrap(), b"retry");
    }

    #[test]
    fn a_failed_commit_still_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.rs");
        let staged = StagedFile::new(&target, b"new").unwrap();
        std::fs::create_dir(&target).unwrap();
        staged.commit().unwrap_err();
        drop(staged);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_of_the_user_beside_the_target_survives() {
        let dir = tempfile::tempdir().unwrap();
        let taken = ".a.rs.0.tmp";
        std::fs::write(dir.path().join("a.rs.tmp"), "mine").unwrap();
        std::fs::write(dir.path().join(taken), "taken").unwrap();
        StagedFile::new(&dir.path().join("a.rs"), b"new").unwrap().commit().unwrap();
        assert_eq!(
            (
                std::fs::read_to_string(dir.path().join("a.rs.tmp")).unwrap(),
                std::fs::read_to_string(dir.path().join(taken)).unwrap(),
                std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
                std::fs::read_dir(dir.path()).unwrap().count(),
            ),
            ("mine".to_owned(), "taken".to_owned(), "new".to_owned(), 3)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_permissions_of_the_old_file_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        StagedFile::new(&path, b"new").unwrap().commit().unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o750);
    }
}
