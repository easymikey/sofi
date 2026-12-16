#[cfg(unix)]
use std::fs::File;
#[cfg(windows)]
use std::fs::OpenOptions;
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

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
/// let watch = sofi_io::absent_watch_path(&project.path().join("sofi.toml"), build.path())?;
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
    let staging = StagedDir::in_dir(out)?;
    prepare_watch(staging.path(), &target)?;
    match fs::rename(staging.path(), &dir) {
        Ok(()) => {
            staging.keep();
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

struct StagedDir {
    path: PathBuf,
    cleanup: bool,
}

impl StagedDir {
    fn in_dir(parent: &Path) -> std::io::Result<Self> {
        (0..=u32::MAX)
            .map(|attempt| parent.join(format!(".sofi-watch.{}.{attempt}.tmp", std::process::id())))
            .map(|candidate| std::fs::create_dir(&candidate).map(|()| candidate))
            .find(|res| !matches!(res, Err(err) if err.kind() == ErrorKind::AlreadyExists))
            .unwrap_or_else(|| Err(std::io::Error::other("no free name for a staging directory")))
            .map(|path| Self { path, cleanup: true })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn keep(mut self) {
        self.cleanup = false;
    }
}

impl Drop for StagedDir {
    fn drop(&mut self) {
        self.cleanup.then(|| std::fs::remove_dir_all(&self.path));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(exe: &Path, root: &Path) -> std::process::Child {
        std::process::Command::new(exe)
            .args(["--exact", "watch::tests::install_watch"])
            .env("SOFI_WATCH_TEST_DIR", root)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn install_watch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::env::var_os("SOFI_WATCH_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| tmp.path().to_owned());
        std::fs::create_dir_all(root.join("target")).unwrap();
        absent_watch_path(&root.join("sofi.toml"), &root.join("target")).unwrap();
    }

    #[test]
    fn concurrent_absent_watch_path_calls_succeed_inside_target_parent() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("target");
        std::fs::create_dir(&out).unwrap();
        let missing = dir.path().join("sofi.toml");
        let exe = std::env::current_exe().unwrap();
        let workers = (0..4).map(|_| worker(&exe, dir.path())).collect::<Vec<_>>();
        assert!(workers.into_iter().all(|mut child| child.wait().unwrap().success()));
        let paths =
            std::fs::read_dir(out).unwrap().map(|item| item.unwrap().path()).collect::<Vec<_>>();
        assert_eq!(paths.len(), 1);
        assert!(watch_dir_matches(&paths[0], &std::path::absolute(&missing).unwrap()));
    }
}
