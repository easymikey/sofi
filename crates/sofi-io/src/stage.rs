use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{ErrorKind, Write as _},
    path::{Path, PathBuf},
};

/// A file written whole beside its `target`, not yet in place; dropping it
/// removes the temporary file.
#[derive(Debug)]
pub struct StagedFile {
    temporary: PathBuf,
    target: PathBuf,
}

impl StagedFile {
    /// `bytes` in a new file beside `target`, with the permissions of `target`.
    ///
    /// # Errors
    /// Returns an error when staging, copying permissions or syncing fails.
    pub fn new(target: &Path, bytes: &[u8]) -> std::io::Result<Self> {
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
    ///
    /// # Errors
    /// Returns the rename error if the destination cannot be replaced.
    pub fn commit(&self) -> std::io::Result<()> {
        std::fs::rename(&self.temporary, &self.target)
    }

    /// Destination of this write.
    #[must_use]
    pub fn target(&self) -> &Path {
        &self.target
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

#[cfg(test)]
mod tests {
    use super::*;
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
