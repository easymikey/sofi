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
///
/// # Errors
///
/// Returns an error if the file cannot be created, truncated or written.
///
/// # Examples
///
/// `write("invalid.txt", [0xff])?` creates a non-UTF-8 fixture.
pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, fs::write(path, content))
}

/// Reads `path` as UTF-8 text.
///
/// # Errors
///
/// Returns an error if the file cannot be read or contains invalid UTF-8.
///
/// # Examples
///
/// `read_text("Cargo.toml")?.contains("[workspace]")` checks for a workspace header.
pub fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    with_path_context(path, fs::read_to_string(path))
}

/// Reads `path` as raw bytes.
///
/// # Errors
///
/// Returns an error if the file cannot be opened or read.
///
/// # Examples
///
/// `read_bytes("bundle.wasm")?.starts_with(b"\0asm")` checks the Wasm signature.
pub fn read_bytes(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    with_path_context(path, fs::read(path))
}

/// Lists immediate children of `dir` in sorted path order.
///
/// # Errors
///
/// Returns an error if the directory cannot be opened or an entry cannot be read.
///
/// # Examples
///
/// `entries("out")?.is_empty()` checks that cleanup removed every output.
pub fn entries(dir: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let dir = dir.as_ref();
    let mut paths = with_path_context(dir, fs::read_dir(dir))?
        .map(|result| result.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_unstable();
    Ok(paths)
}

/// Reports whether `path` is a real directory without following symlinks.
///
/// # Errors
///
/// Returns an error if `path` is missing or its metadata is inaccessible.
///
/// # Examples
///
/// `is_dir(Path::new("out"))?` returns `false` for a symlink to a directory.
pub fn is_dir(path: &Path) -> io::Result<bool> {
    Ok(with_path_context(path, fs::symlink_metadata(path))?.is_dir())
}

/// Resolves `path` to its canonical absolute path.
///
/// # Errors
///
/// Returns an error if a path component is missing or cannot be resolved.
///
/// # Examples
///
/// `canonicalize("link")? == canonicalize("target")?` compares resolved paths.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    with_path_context(path, fs::canonicalize(path))
}

/// Moves `from` to `to`.
///
/// # Errors
///
/// Returns an error if the move fails, for example across filesystems.
///
/// # Examples
///
/// `rename("sofi.lock", "sofi.lock.bak")?` saves the lockfile before a test.
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let from = from.as_ref();
    with_path_context(from, fs::rename(from, to))
}

/// Creates a new directory at `path`, including missing parent directories.
///
/// # Errors
///
/// Returns an error if `path` already exists or any directory cannot be created.
///
/// # Examples
///
/// `create_dir("project/src")?` also creates `project` if needed.
pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        with_path_context(parent, fs::create_dir_all(parent))?;
    }
    with_path_context(path, fs::create_dir(path))
}

/// Copies `source` to `destination`.
///
/// # Errors
///
/// Returns an error if the source cannot be read or the destination cannot be written.
///
/// # Examples
///
/// `copy("fixture.toml", "Cargo.toml")?` installs a test manifest.
pub fn copy(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    let destination = destination.as_ref();
    with_path_context(destination, fs::copy(source, destination))?;
    Ok(())
}

/// Creates a symbolic link at `path` pointing to `target`.
///
/// # Errors
///
/// Returns an error if `path` is occupied or the link cannot be created.
///
/// # Examples
///
/// `symlink("missing", "link")?` can create a dangling link.
#[cfg(unix)]
pub fn symlink(target: impl AsRef<Path>, path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, std::os::unix::fs::symlink(target, path))
}

/// Moves `path` to `target` and replaces `path` with a symbolic link to `target`.
///
/// # Errors
///
/// Returns an error if the move or link creation fails. A failed link leaves the move in place.
///
/// # Examples
///
/// `redirect(&out, &outside)?` tests writes through a redirected output directory.
#[cfg(unix)]
pub fn redirect(path: &Path, target: &Path) -> io::Result<()> {
    fs::rename(path, target)?;
    symlink(target, path)
}

/// Checks whether `path` exists without masking permission errors.
///
/// # Errors
///
/// Returns an error if existence cannot be determined. Missing paths yield `false`.
///
/// # Examples
///
/// `exists("sofi.lock")?` distinguishes an absent lockfile from an inaccessible one.
pub fn exists(path: impl AsRef<Path>) -> io::Result<bool> {
    path.as_ref().try_exists()
}

/// Reports whether `path` resolves to a regular file.
///
/// # Errors
///
/// Returns an error if the target is missing or its metadata is inaccessible.
///
/// # Examples
///
/// `is_file("bundle.js")?` follows symlinks to the generated file.
pub fn is_file(path: impl AsRef<Path>) -> io::Result<bool> {
    let path = path.as_ref();
    Ok(with_path_context(path, fs::metadata(path))?.is_file())
}

/// Removes the file at `path`.
///
/// # Errors
///
/// Returns an error if the file is missing or cannot be removed.
///
/// # Examples
///
/// `remove_conflict("out")?` clears a file blocking directory creation.
pub fn remove_conflict(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    with_path_context(path, fs::remove_file(path))
}

/// Creates or truncates `path`, then sets its length to `len` bytes.
///
/// # Errors
///
/// Returns an error if the file cannot be opened for writing or resized.
///
/// # Examples
///
/// `sparse(&input, limit + 1)?` creates an oversized input without allocating a buffer.
pub fn sparse(path: &Path, len: u64) -> io::Result<()> {
    fs::File::options().write(true).create(true).truncate(true).open(path)?.set_len(len)
}

/// Sets Unix permissions on an open `file`.
///
/// # Errors
///
/// Returns an error if the OS rejects the permission change.
///
/// # Examples
///
/// `chmod(&script, 0o755)?` makes a test script executable.
#[cfg(unix)]
pub fn chmod(file: &fs::File, mode: u32) -> io::Result<()> {
    file.set_permissions(fs::Permissions::from_mode(mode))
}

/// Sets the modification time of `path` to `UNIX_EPOCH + since_epoch`.
///
/// # Errors
///
/// Returns an error if the file cannot be opened for writing or its timestamp cannot be set.
///
/// # Panics
///
/// Panics if the timestamp exceeds the platform's time range.
///
/// # Examples
///
/// `set_modified(&input, Duration::from_secs(60))?` puts `input` one minute past the epoch.
pub fn set_modified(path: &Path, since_epoch: Duration) -> io::Result<()> {
    fs::File::options().write(true).open(path)?.set_modified(UNIX_EPOCH + since_epoch)
}

/// Marks `path` with the Unix epoch timestamp.
///
/// # Errors
///
/// Returns an error if [`set_modified`] cannot set the timestamp.
///
/// # Examples
///
/// `mark_unchanged(&output)?` marks an output before a repeat build.
pub fn mark_unchanged(path: &Path) -> io::Result<()> {
    set_modified(path, Duration::ZERO)
}

/// Reports whether `path` still carries the Unix epoch timestamp.
///
/// # Errors
///
/// Returns an error if the file's modification time cannot be read.
///
/// # Examples
///
/// `still_marked(&output)?` checks whether a build preserved the marker from [`mark_unchanged`].
pub fn still_marked(path: &Path) -> io::Result<bool> {
    Ok(fs::metadata(path)?.modified()? == UNIX_EPOCH)
}

/// Runs `work` and returns its result alongside elapsed wall-clock time.
pub fn measure<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    (work(), start.elapsed())
}

/// Runs `cargo metadata --no-deps --format-version 1` in `root`.
///
/// # Errors
///
/// Returns an error if Cargo cannot be run or its output captured. Check the exit status separately.
///
/// # Examples
///
/// `cargo_metadata(&root)?.stdout` contains the workspace JSON on success.
pub fn cargo_metadata(root: &Path) -> io::Result<Output> {
    Command::new(env!("CARGO"))
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
}

/// Runs an offline `cargo tree` query for normal and build dependencies in `root`.
///
/// # Errors
///
/// Returns an error if Cargo cannot be run or its output captured. Check the exit status separately.
///
/// # Examples
///
/// `cargo_tree(&root, &["-p", "sofi-types"])?` limits the query to one package.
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
///
/// # Errors
///
/// Returns an error if the current test executable cannot be located.
///
/// # Examples
///
/// `ignored_test("tests::build")?.current_dir(&project).output()?` isolates a build.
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
///
/// # Errors
///
/// Returns an error if the source cannot be read or passed to `rustfmt`, or `rustfmt` cannot run.
///
/// # Examples
///
/// `check_format("generated.rs")?.success()` checks whether the generated code is formatted.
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

/// Builds the locked Maud dependency and reports its artifacts for standalone callers.
///
/// # Errors
///
/// Returns an error if Cargo cannot be run or its output captured.
///
/// # Examples
///
/// `maud_artifacts()?.stdout` contains Cargo's JSON messages on success.
pub fn maud_artifacts() -> io::Result<Output> {
    Command::new(env!("CARGO"))
        .args(["build", "--locked", "--offline", "--message-format=json", "-p", "sofi", "--lib"])
        .output()
}

/// Returns a `rustc --edition=2024` command builder.
#[must_use]
pub fn rustc() -> Command {
    let mut command = Command::new("rustc");
    command.arg("--edition=2024");
    command
}

/// Executes the binary at `path` and captures its output.
///
/// # Errors
///
/// Returns an error if the binary cannot be run or its output captured.
///
/// # Examples
///
/// `run_binary(&binary)?.status.code()` retrieves the program's exit code.
pub fn run_binary(path: &Path) -> io::Result<Output> {
    Command::new(path).output()
}

/// Returns a Rustdoc test command for a standalone consumer.
///
/// # Examples
///
/// `doctests("bindings", &source).output()?.status.success()` checks the examples.
#[must_use]
pub fn doctests(name: &str, path: &Path) -> Command {
    let mut command = Command::new("rustdoc");
    command.args(["--test", "--edition", "2024", "--crate-name", name]).arg(path);
    command
}

/// Spawns `work` on a fresh thread with a 2 MiB stack.
///
/// # Errors
///
/// Returns an error if the OS cannot create the thread.
///
/// # Examples
///
/// `worker(move || parse(input))?.join()` runs a parser with a fixed stack budget.
pub fn worker<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(work)
}
