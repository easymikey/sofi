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

/// Populate or replace one file, preserving arbitrary bytes (including invalid UTF-8).
///
/// # Errors
/// Reports a missing parent directory or write failure with the fixture path.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// fixture::write("invalid.txt", [0xff])?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, fs::write(path, content))
}

/// Read a source file or generated output as UTF-8.
///
/// # Errors
/// Reports the path on read or decoding failure.
///
/// # Examples
/// ```
/// # use sofi_test_common::fixture;
/// assert!(fixture::read_text("Cargo.toml")?.contains("[package]"));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    with_path_context(path, fs::read_to_string(path))
}

/// Inspect a binary fixture without decoding it.
///
/// # Errors
/// Reports the path on read failure.
///
/// # Examples
/// ```
/// # use sofi_test_common::fixture;
/// assert!(!fixture::read_bytes("Cargo.toml")?.is_empty());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_bytes(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    with_path_context(path, fs::read(path))
}

/// Immediate children, in path order, including hidden files and links.
///
/// # Errors
/// Returns the first directory or entry error rather than a partial listing.
pub fn entries(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let dir = dir.as_ref();
    let mut paths = with_path_context(dir, fs::read_dir(dir))?
        .map(|result| result.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_unstable();
    Ok(paths)
}

/// Whether a source walker can descend without following a symbolic link.
///
/// # Errors
/// Returns the metadata error for an inaccessible entry.
///
/// # Examples
/// ```
/// # use sofi_test_common::fixture;
/// assert!(fixture::is_dir(std::path::Path::new("src"))?);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn is_dir(path: &Path) -> io::Result<bool> {
    Ok(with_path_context(path, fs::symlink_metadata(path))?.is_dir())
}

/// Resolve a project root for comparison with canonical input paths.
///
/// # Errors
/// Reports the path if the root cannot be resolved.
///
/// # Examples
/// ```
/// # use sofi_test_common::fixture;
/// assert!(fixture::canonicalize(".")?.is_absolute());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    with_path_context(path, fs::canonicalize(path))
}

/// Create a new fixture subtree, including missing ancestors.
///
/// # Errors
/// Reports a conflict with an existing leaf or a directory creation failure.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// fixture::create_dir("project/src/generated")?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        with_path_context(parent, fs::create_dir_all(parent))?;
    }
    with_path_context(path, fs::create_dir(path))
}

/// Place a copy of an existing file in a temporary project.
///
/// # Errors
/// Reports copy failures at the destination.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// fixture::copy("Cargo.toml", "project/Cargo.toml")?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn copy(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    let destination = destination.as_ref();
    with_path_context(destination, fs::copy(source, destination))?;
    Ok(())
}

/// Create a link, including links with deliberately absent targets.
///
/// # Errors
/// Reports link creation failures.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// fixture::symlink("missing.rs", "broken.rs")?;
/// # Ok::<(), std::io::Error>(())
/// ```
#[cfg(unix)]
pub fn symlink(target: impl AsRef<Path>, path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, std::os::unix::fs::symlink(target, path))
}

/// Move an existing cache entry aside and replace it with a link to the same data.
///
/// # Errors
/// Returns the first rename or link creation error.
#[cfg(unix)]
pub fn redirect(path: &Path, target: &Path) -> io::Result<()> {
    fs::rename(path, target)?;
    symlink(target, path)
}

/// Check presence without mistaking permission failures for missing output.
///
/// # Errors
/// Returns the filesystem error if presence cannot be determined.
///
/// # Examples
/// ```
/// # use sofi_test_common::fixture;
/// assert!(fixture::exists("Cargo.toml")?);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn exists(path: impl AsRef<Path>) -> io::Result<bool> {
    path.as_ref().try_exists()
}

/// Check for a regular generated file.
///
/// # Errors
/// Reports missing output and metadata errors with the file path.
///
/// # Examples
/// ```
/// # use sofi_test_common::fixture;
/// assert!(fixture::is_file("Cargo.toml")?);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn is_file(path: impl AsRef<Path>) -> io::Result<bool> {
    let path = path.as_ref();
    Ok(with_path_context(path, fs::metadata(path))?.is_file())
}

/// Remove a conflicting file before retrying a build.
///
/// # Errors
/// Reports removal failures with the file path.
pub fn remove_conflict(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, fs::remove_file(path))
}

/// Creates or truncates a fixture to the specified length without writing its contents.
///
/// # Errors
/// Returns a creation or resize error.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// fixture::sparse(std::path::Path::new("oversized.js"), 64 * 1024 * 1024 + 1)?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn sparse(path: &Path, len: u64) -> io::Result<()> {
    fs::File::options().write(true).create(true).truncate(true).open(path)?.set_len(len)
}

/// Sets permissions on an open fixture so even mode `000` can be restored.
///
/// # Errors
/// Returns the permissions error.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// let file = std::fs::File::open("private.rs")?;
/// fixture::chmod(&file, 0o600)?;
/// # Ok::<(), std::io::Error>(())
/// ```
#[cfg(unix)]
pub fn chmod(file: &fs::File, mode: u32) -> io::Result<()> {
    file.set_permissions(fs::Permissions::from_mode(mode))
}

/// Sets the modification time without changing contents.
///
/// # Panics
/// Panics if the requested timestamp is outside the platform's range.
///
/// # Errors
/// Returns an open or timestamp error.
///
/// # Examples
/// ```no_run
/// # use sofi_test_common::fixture;
/// fixture::set_modified(std::path::Path::new("old.rs"), std::time::Duration::from_secs(60))?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn set_modified(path: &Path, since_epoch: Duration) -> io::Result<()> {
    fs::File::options().write(true).open(path)?.set_modified(UNIX_EPOCH + since_epoch)
}

/// Mark an output with the Unix epoch so even an immediate rewrite is detectable.
///
/// # Errors
/// Returns open or timestamp errors.
pub fn mark_unchanged(path: &Path) -> io::Result<()> {
    set_modified(path, Duration::ZERO)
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
