//! On-disk projects, generated outputs and Rust toolchain probes for integration tests.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output},
    time::{Duration, Instant, UNIX_EPOCH},
};

fn at<T>(path: &Path, result: io::Result<T>) -> io::Result<T> {
    result.map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
}

/// Populate or replace one file, preserving arbitrary bytes (including invalid UTF-8).
///
/// # Errors
/// Reports a missing parent directory or write failure with the fixture path.
pub fn put(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    at(path, fs::write(path, content))
}

/// Read a source file or generated output as UTF-8.
///
/// # Errors
/// Reports the path on read or decoding failure.
pub fn text(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    at(path, fs::read_to_string(path))
}

/// Inspect a binary fixture without decoding it.
///
/// # Errors
/// Reports the path on read failure.
pub fn bytes(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    at(path, fs::read(path))
}

/// Immediate children, in path order, including hidden files and links.
///
/// # Errors
/// Returns the first directory or entry error rather than a partial listing.
pub fn entries(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let dir = dir.as_ref();
    let mut paths = at(dir, fs::read_dir(dir))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_unstable();
    Ok(paths)
}

/// Whether a source walker can descend without following a symbolic link.
///
/// # Errors
/// Returns the metadata error for an inaccessible entry.
pub fn directory(path: &Path) -> io::Result<bool> {
    Ok(at(path, fs::symlink_metadata(path))?.is_dir())
}

/// Resolve a project root for comparison with canonical input paths.
///
/// # Errors
/// Reports the path if the root cannot be resolved.
pub fn root(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    at(path, fs::canonicalize(path))
}

/// Create a new fixture subtree, including missing ancestors.
///
/// # Errors
/// Reports a conflict with an existing leaf or a directory creation failure.
pub fn new_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        at(parent, fs::create_dir_all(parent))?;
    }
    at(path, fs::create_dir(path))
}

/// Place a copy of an existing manifest in a temporary project.
///
/// # Errors
/// Reports copy failures at the destination.
pub fn copy_manifest(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    let destination = destination.as_ref();
    at(destination, fs::copy(source, destination))?;
    Ok(())
}

/// Create a link, including links with deliberately absent targets.
///
/// # Errors
/// Reports link creation failures.
#[cfg(unix)]
pub fn link(target: impl AsRef<Path>, path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    at(path, std::os::unix::fs::symlink(target, path))
}

/// Move an existing cache entry aside and replace it with a link to the same data.
///
/// # Errors
/// Returns the first rename or link creation error.
#[cfg(unix)]
pub fn redirect(path: &Path, target: &Path) -> io::Result<()> {
    fs::rename(path, target)?;
    link(target, path)
}

/// Check presence without mistaking permission failures for missing output.
///
/// # Errors
/// Returns the filesystem error if presence cannot be determined.
pub fn present(path: impl AsRef<Path>) -> io::Result<bool> {
    path.as_ref().try_exists()
}

/// Check for a regular generated file.
///
/// # Errors
/// Reports missing output and metadata errors with the file path.
pub fn regular_file(path: impl AsRef<Path>) -> io::Result<bool> {
    let path = path.as_ref();
    Ok(at(path, fs::metadata(path))?.is_file())
}

/// Remove a conflicting file before retrying a build.
///
/// # Errors
/// Reports removal failures with the file path.
pub fn remove_conflict(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    at(path, fs::remove_file(path))
}

/// Mark an output with the Unix epoch so even an immediate rewrite is detectable.
///
/// # Errors
/// Returns open or timestamp errors.
pub fn mark_unchanged(path: &Path) -> io::Result<()> {
    fs::File::options().write(true).open(path)?.set_modified(UNIX_EPOCH)
}

/// Whether an output still carries the timestamp set by [`mark_unchanged`].
///
/// # Errors
/// Returns missing file or timestamp errors.
pub fn still_marked(path: &Path) -> io::Result<bool> {
    Ok(fs::metadata(path)?.modified()? == UNIX_EPOCH)
}

/// Time only the workload of a scaling test, excluding fixture setup and assertions.
pub fn measure<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    (work(), start.elapsed())
}

/// Read Cargo's workspace graph without resolving external dependencies.
///
/// # Errors
/// Returns an error if Cargo cannot be launched.
pub fn cargo_metadata(root: &Path) -> io::Result<Output> {
    Command::new(env!("CARGO"))
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
}

/// Prepare an isolated run of a single ignored test as a build script.
///
/// # Errors
/// Returns an error if the test executable cannot be located.
pub fn ignored_test(name: &str) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["--ignored", "--exact", name]);
    Ok(command)
}

/// The runtime project directory injected into a build-script subprocess.
#[must_use]
pub fn manifest_dir() -> Option<PathBuf> {
    std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from)
}

/// Check a generated source file against the workspace edition and style.
///
/// # Errors
/// Returns an error if the file cannot be read or rustfmt cannot be run.
pub fn check_format(path: impl AsRef<Path>) -> io::Result<ExitStatus> {
    use io::Write as _;
    let content = bytes(path)?;
    let mut child = Command::new("rustfmt")
        .args(["--check", "--edition", "2024"])
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&content)?;
    }
    child.wait()
}

/// Compile a standalone consumer in the workspace edition.
#[must_use]
pub fn rustc() -> Command {
    let mut command = Command::new("rustc");
    command.arg("--edition=2024");
    command
}

/// Execute a compiled fixture and capture its diagnostics.
///
/// # Errors
/// Returns an error if the fixture cannot be run.
pub fn run_binary(path: &Path) -> io::Result<Output> {
    Command::new(path).output()
}

/// Run doctests on a generated consumer as a standalone crate.
///
/// # Errors
/// Returns an error if rustdoc cannot be run.
pub fn doctests(name: &str, path: &Path) -> io::Result<Output> {
    Command::new("rustdoc")
        .args(["--test", "--edition", "2024", "--crate-name", name])
        .arg(path)
        .output()
}

/// Start a fresh worker with isolated thread locals and a 2 MiB stack.
/// The test joins it to inspect success or a panic after all guards ran.
///
/// # Errors
/// Returns the thread creation error.
pub fn worker<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(work)
}
