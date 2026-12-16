use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{ErrorKind, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// A file written whole beside its `target`, not yet in place; dropping it
/// removes the temporary file unless the write has been committed.
#[derive(Debug)]
pub struct StagedFile {
    temporary: PathBuf,
    target: PathBuf,
    pending: AtomicBool,
}

impl StagedFile {
    /// `bytes` in a new file beside `target`, with the permissions of `target`.
    ///
    /// # Errors
    /// Returns an error when staging, copying permissions or syncing fails.
    pub fn new(target: &Path, bytes: &[u8]) -> std::io::Result<Self> {
        let refused = || std::io::Error::new(ErrorKind::IsADirectory, "the target is a directory");
        let old = match std::fs::metadata(target) {
            Ok(meta) if meta.is_dir() => Err(refused()),
            Ok(meta) => Ok(Some(meta.permissions())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }?;
        let (file, temporary) = create_temporary(target)?;
        let staged =
            Self { temporary, target: target.to_path_buf(), pending: AtomicBool::new(true) };
        // Set before the text goes in, so a token is never readable by others.
        old.map(|permissions| file.set_permissions(permissions)).unwrap_or(Ok(()))?;
        (&file).write_all(bytes)?;
        file.sync_all()?;
        Ok(staged)
    }

    /// Moves the file into place once. Failed renames can be retried.
    ///
    /// # Examples
    /// ```
    /// let dir = tempfile::tempdir()?;
    /// let staged = sofi_io::StagedFile::new(&dir.path().join("out"), b"new")?;
    /// staged.commit()?;
    /// assert_eq!(std::fs::read(staged.target())?, b"new");
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// # Errors
    /// Returns the rename error, or [`ErrorKind::AlreadyExists`] if another
    /// commit is in progress or has succeeded.
    pub fn commit(&self) -> std::io::Result<()> {
        // Claim the name before renaming: another writer may reuse it immediately.
        self.pending
            .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| std::io::Error::new(ErrorKind::AlreadyExists, "commit already started"))?;
        std::fs::rename(&self.temporary, &self.target)
            .inspect_err(|_| self.pending.store(true, Ordering::Release))
    }

    /// Destination of this write.
    #[must_use]
    pub fn target(&self) -> &Path {
        &self.target
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        drop(self.pending.get_mut().then(|| std::fs::remove_file(&self.temporary)));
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let taken = format!(".a.rs.{}.0.tmp", std::process::id());
        std::fs::write(dir.path().join("a.rs.tmp"), "mine").unwrap();
        std::fs::write(dir.path().join(&taken), "taken").unwrap();
        StagedFile::new(&dir.path().join("a.rs"), b"new").unwrap().commit().unwrap();
        assert_eq!(
            (
                std::fs::read_to_string(dir.path().join("a.rs.tmp")).unwrap(),
                std::fs::read_to_string(dir.path().join(&taken)).unwrap(),
                std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
                std::fs::read_dir(dir.path()).unwrap().count(),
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
        StagedFile::new(&path, b"new").unwrap().commit().unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o750);
    }
}
