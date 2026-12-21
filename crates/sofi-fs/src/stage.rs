use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions, Permissions},
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use sha2::{Digest as _, Sha256};

/// Records the contents observed during planning without retaining the file or its text.
///
/// # Examples
/// ```
/// let file = tempfile::NamedTempFile::new()?;
/// let original = sofi_fs::OutputSnapshot::from(b"".as_slice());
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
        Self::Present(Sha256::digest(bytes).into())
    }
}

impl OutputSnapshot {
    /// Checks the current directory entry against this snapshot without reserving the path.
    /// The check and any subsequent rename or removal are separate operations.
    ///
    /// # Errors
    /// Returns [`ErrorKind::AlreadyExists`] on a conflict or the inspection error.
    ///
    /// # Examples
    /// ```
    /// let dir = tempfile::tempdir()?;
    /// sofi_fs::OutputSnapshot::Missing.verify(&dir.path().join("out.rs"))?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn verify(self, path: &Path) -> io::Result<()> {
        inspect_output(path, Some(self)).map(drop)
    }
}

fn inspect_output(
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
            let mut hash = Sha256::new();
            io::copy(&mut File::open(path)?, &mut hash)?;
            (OutputSnapshot::Present(hash.finalize().into()), Some(meta.permissions()))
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
///
/// # Examples
/// See [`StagedFile::commit`].
#[derive(Debug)]
pub struct StagedFile {
    temporary: PathBuf,
    target: PathBuf,
    original: OutputSnapshot,
    pending: AtomicBool,
}

impl StagedFile {
    /// Stages `bytes` against the current contents and permissions of `target`.
    ///
    /// # Errors
    /// Returns an error when reading the target, staging, copying permissions or syncing fails.
    ///
    /// # Examples
    /// See [`Self::commit`].
    pub fn new(target: &Path, bytes: &[u8]) -> io::Result<Self> {
        Self::stage(target, bytes, None)
    }

    /// Stages `bytes` only if `target` still matches the plan's `original` snapshot.
    ///
    /// # Errors
    /// Returns [`ErrorKind::AlreadyExists`] on a conflict or any error from [`Self::new`].
    ///
    /// # Examples
    /// ```
    /// use sofi_fs::{OutputSnapshot, StagedFile};
    /// let dir = tempfile::tempdir()?;
    /// let path = dir.path().join("out.rs");
    /// StagedFile::new_if_unchanged(&path, b"new", OutputSnapshot::Missing)?.commit()?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn new_if_unchanged(
        target: &Path,
        bytes: &[u8],
        original: OutputSnapshot,
    ) -> io::Result<Self> {
        Self::stage(target, bytes, Some(original))
    }

    fn stage(target: &Path, bytes: &[u8], expected: Option<OutputSnapshot>) -> io::Result<Self> {
        let (original, original_permissions) = inspect_output(target, expected)?;
        let (file, temporary) = create_staging_file(target)?;
        let staged = Self {
            temporary,
            target: target.to_path_buf(),
            original,
            pending: AtomicBool::new(true),
        };
        // Set before the text goes in, so a token is never readable by others.
        original_permissions
            .map(|permissions| file.set_permissions(permissions))
            .unwrap_or(Ok(()))?;
        (&file).write_all(bytes)?;
        file.sync_all()?;
        Ok(staged)
    }

    /// Rechecks the destination, then renames the staged file into place once.
    /// Another writer can still race the rename after the check. Failures can be retried.
    ///
    /// # Examples
    /// ```
    /// let dir = tempfile::tempdir()?;
    /// let staged = sofi_fs::StagedFile::new(&dir.path().join("out"), b"new")?;
    /// staged.commit()?;
    /// assert_eq!(std::fs::read(staged.target())?, b"new");
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// # Errors
    /// Returns the inspection or rename error, or [`ErrorKind::AlreadyExists`] if the target
    /// changed or another commit is in progress or has succeeded.
    pub fn commit(&self) -> io::Result<()> {
        // Claim this staged file once: another writer may reuse its temporary name after rename.
        self.pending
            .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| io::Error::new(ErrorKind::AlreadyExists, "commit already started"))?;
        self.original
            .verify(&self.target)
            .and_then(|()| fs::rename(&self.temporary, &self.target))
            .inspect_err(|_| self.pending.store(true, Ordering::Release))
    }

    /// Returns the destination of this write.
    ///
    /// # Examples
    /// See [`Self::commit`].
    #[must_use]
    pub fn target(&self) -> &Path {
        &self.target
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        drop(self.pending.get_mut().then(|| fs::remove_file(&self.temporary)));
    }
}

/// A new file beside `target` under a name no other file has: `create_new`
/// fails on a taken one, so a file of the user or of a concurrent run stays.
fn create_staging_file(target: &Path) -> io::Result<(File, PathBuf)> {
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

    use crate::StagedFile;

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
