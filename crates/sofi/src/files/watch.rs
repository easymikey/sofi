#[cfg(unix)]
use std::fs::File;
use std::{
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
#[cfg(windows)]
use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt as _};

/// Prepares a Cargo watch for missing settings, a missing lockfile or a declaration with a fallback.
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
/// let watch = sofi::cli_files::absent_watch_path(&project.path().join("sofi.toml"), build.path())?;
/// assert_eq!(watch, project.path().canonicalize()?);
/// # Ok(())
/// # }
/// ```
pub fn absent_watch_path(path: &Path, out: &Path) -> io::Result<PathBuf> {
    let has_ts_fallback =
        matches!(path.extension().and_then(|ext| ext.to_str()), Some("mts" | "cts"))
            && fs::metadata(path.with_extension("ts")).is_ok_and(|meta| meta.is_file());
    if !has_ts_fallback && !path.ends_with("sofi.toml") && !path.ends_with("sofi.lock") {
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
    let watch_dir = out.join(format!(".sofi-watch-{:016x}", hash.finish()));
    if watches_target(&watch_dir, &target) {
        return Ok(watch_dir);
    }
    let staging = StagingDir::new_in(out)?;
    create_watch_link(staging.path(), &target)?;
    match fs::rename(staging.path(), &watch_dir) {
        Ok(()) => {
            staging.disarm_cleanup();
            Ok(watch_dir)
        }
        Err(err)
            if matches!(err.kind(), ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty)
                && watches_target(&watch_dir, &target) =>
        {
            Ok(watch_dir)
        }
        Err(err) => Err(err),
    }
}

struct StagingDir(Option<PathBuf>);

impl StagingDir {
    fn new_in(parent: &Path) -> io::Result<Self> {
        (0..=u32::MAX)
            .map(|attempt| parent.join(format!(".sofi-watch.{attempt}.tmp")))
            .map(|candidate| fs::create_dir(&candidate).map(|()| candidate))
            .find(|res| !matches!(res, Err(err) if err.kind() == ErrorKind::AlreadyExists))
            .unwrap_or_else(|| Err(io::Error::other("no free name for a staging directory")))
            .map(|path| Self(Some(path)))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    fn disarm_cleanup(mut self) {
        self.0.take();
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        drop(self.0.take().map(fs::remove_dir_all));
    }
}

fn watches_target(dir: &Path, target: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
        && fs::read_link(dir.join("input")).is_ok_and(|link| link == target)
}

// Creating the link is not itself a change to the input.
#[cfg(unix)]
fn create_watch_link(dir: &Path, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, dir.join("input"))?;
    File::open(dir)?.set_modified(std::time::UNIX_EPOCH)
}

#[cfg(windows)]
fn create_watch_link(dir: &Path, target: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(target, dir.join("input")).map_err(|err| {
        io::Error::new(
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
fn create_watch_link(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(ErrorKind::Unsupported, "use an external CARGO_TARGET_DIR"))
}

#[cfg(test)]
mod tests {
    use crate::files::watch::absent_watch_path;

    #[test]
    fn absent_watch_path_tracks_missing_config_in_parent_when_out_is_external() {
        let project = tempfile::tempdir().unwrap();
        let build = tempfile::tempdir().unwrap();
        let watch = absent_watch_path(&project.path().join("sofi.toml"), build.path()).unwrap();
        assert_eq!(watch, std::fs::canonicalize(project.path()).unwrap());
    }
}
