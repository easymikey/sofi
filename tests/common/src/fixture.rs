//! On-disk projects, generated outputs and Rust toolchain probes for integration tests.
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output},
    time::{Duration, Instant, UNIX_EPOCH},
};

fn with_path_context<T>(path: &Path, result: io::Result<T>) -> io::Result<T> {
    result.map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
}

/// Writes `content` to `path`, preserving arbitrary bytes.
pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, fs::write(path, content))
}

/// Reads `path` as UTF-8 text.
pub fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    with_path_context(path, fs::read_to_string(path))
}

/// Reads `path` as raw bytes.
pub fn read_bytes(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    with_path_context(path, fs::read(path))
}

/// Lists immediate children of `dir` in sorted path order.
pub fn entries(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let dir = dir.as_ref();
    let mut paths = with_path_context(dir, fs::read_dir(dir))?
        .map(|result| result.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_unstable();
    Ok(paths)
}

/// Reports whether `path` is a real directory without following symlinks.
pub fn is_dir(path: &Path) -> io::Result<bool> {
    Ok(with_path_context(path, fs::symlink_metadata(path))?.is_dir())
}

/// Resolves `path` to its canonical absolute path.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    with_path_context(path, fs::canonicalize(path))
}

/// Moves `from` to `to`.
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let from = from.as_ref();
    with_path_context(from, fs::rename(from, to))
}

/// Creates a new directory at `path`, including missing parent directories.
pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        with_path_context(parent, fs::create_dir_all(parent))?;
    }
    with_path_context(path, fs::create_dir(path))
}

/// Copies `source` to `destination`.
pub fn copy(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    let destination = destination.as_ref();
    with_path_context(destination, fs::copy(source, destination))?;
    Ok(())
}

/// Creates a symbolic link at `path` pointing to `target`.
#[cfg(unix)]
pub fn symlink(target: impl AsRef<Path>, path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, std::os::unix::fs::symlink(target, path))
}

/// Moves `path` to `target` and replaces `path` with a symbolic link to `target`.
#[cfg(unix)]
pub fn redirect(path: &Path, target: &Path) -> io::Result<()> {
    fs::rename(path, target)?;
    symlink(target, path)
}

/// Checks whether `path` exists without masking permission errors.
pub fn exists(path: impl AsRef<Path>) -> io::Result<bool> {
    path.as_ref().try_exists()
}

/// Reports whether `path` resolves to a regular file.
pub fn is_file(path: impl AsRef<Path>) -> io::Result<bool> {
    let path = path.as_ref();
    Ok(with_path_context(path, fs::metadata(path))?.is_file())
}

/// Removes the file at `path`.
pub fn remove_conflict(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, fs::remove_file(path))
}

/// Creates or resizes `path` to `len` bytes without writing contents.
pub fn sparse(path: &Path, len: u64) -> io::Result<()> {
    fs::File::options().write(true).create(true).truncate(true).open(path)?.set_len(len)
}

/// Sets Unix permissions on an open `file`.
#[cfg(unix)]
pub fn chmod(file: &fs::File, mode: u32) -> io::Result<()> {
    file.set_permissions(fs::Permissions::from_mode(mode))
}

/// Sets the modification time of `path` to `UNIX_EPOCH + since_epoch`.
pub fn set_modified(path: &Path, since_epoch: Duration) -> io::Result<()> {
    fs::File::options().write(true).open(path)?.set_modified(UNIX_EPOCH + since_epoch)
}

/// Marks `path` with the Unix epoch timestamp.
pub fn mark_unchanged(path: &Path) -> io::Result<()> {
    set_modified(path, Duration::ZERO)
}

/// Reports whether `path` still carries the Unix epoch timestamp.
pub fn still_marked(path: &Path) -> io::Result<bool> {
    Ok(fs::metadata(path)?.modified()? == UNIX_EPOCH)
}

/// Runs `work` and returns its result alongside elapsed wall-clock time.
pub fn measure<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    (work(), start.elapsed())
}

/// Runs `cargo metadata --no-deps --format-version 1` in `root`.
pub fn cargo_metadata(root: &Path) -> io::Result<Output> {
    Command::new(env!("CARGO"))
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
}

/// Runs an offline `cargo tree` query for normal and build dependencies in `root`.
pub fn cargo_tree(root: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "tree",
            "--locked",
            "--offline",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .args(args)
        .output()
}

/// Builds a subprocess command running a single `#[ignore]` test by exact `name`.
pub fn ignored_test(name: &str) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["--ignored", "--exact", name]);
    Ok(command)
}

/// Returns `CARGO_MANIFEST_DIR` from the process environment, if set.
#[must_use]
pub fn manifest_dir() -> Option<PathBuf> {
    std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from)
}

/// Checks `path` against `rustfmt --check --edition 2024`.
pub fn check_format(path: impl AsRef<Path>) -> io::Result<ExitStatus> {
    let content = read_bytes(path)?;
    let mut child = Command::new("rustfmt")
        .args(["--check", "--edition", "2024"])
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&content)?;
    }
    child.wait()
}

/// Returns a `rustc --edition=2024` command builder.
#[must_use]
pub fn rustc() -> Command {
    let mut command = Command::new("rustc");
    command.arg("--edition=2024");
    command
}

/// Executes the binary at `path` and captures its output.
pub fn run_binary(path: &Path) -> io::Result<Output> {
    Command::new(path).output()
}

/// Runs `rustdoc --test --edition 2024` on `path` under crate `name`.
pub fn doctests(name: &str, path: &Path) -> io::Result<Output> {
    Command::new("rustdoc")
        .args(["--test", "--edition", "2024", "--crate-name", name])
        .arg(path)
        .output()
}

/// Spawns `work` on a fresh thread with a 2 MiB stack.
pub fn worker<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(work)
}
