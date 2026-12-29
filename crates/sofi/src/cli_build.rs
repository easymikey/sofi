//! Cargo build-script integration via the installed `sofi` CLI.
//! Enable `build` to run the same API in process.

use std::{
    error, fmt, io,
    path::{Path, PathBuf},
};

use crate::build_host::{self, ExitStatus};

/// Failure while delegating a build script run to the `sofi` CLI binary.
#[non_exhaustive]
pub enum BuildError {
    /// Cargo's `OUT_DIR` environment variable was unset or empty.
    MissingOutDir,
    /// Cargo did not specify the manifest directory.
    MissingManifestDir,
    /// The `sofi` CLI binary could not be found on `PATH` or at `SOFI_BIN`.
    MissingCli {
        /// The binary path or command name that was attempted.
        bin: PathBuf,
        /// The underlying OS not-found error.
        source: io::Error,
    },
    /// Spawning the `sofi` CLI process failed for a reason other than a missing binary.
    Spawn {
        /// The binary path or command name that was attempted.
        bin: PathBuf,
        /// The underlying OS process error.
        source: io::Error,
    },
    /// The `sofi build` invocation exited with a non-zero status.
    Failed {
        /// The binary path or command name that was invoked.
        bin: PathBuf,
        /// The exit status returned by the CLI process.
        status: ExitStatus,
        /// Captured standard error from the CLI process.
        stderr: String,
    },
    /// Writing build-script directives or decoding process output failed.
    Io(io::Error),
}

const MISSING_MANIFEST_DIR: &str = "missing CARGO_MANIFEST_DIR; run from a Cargo build script";
const MISSING_OUT_DIR: &str = "missing OUT_DIR environment variable; run from a Cargo build script";

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingManifestDir => f.write_str(MISSING_MANIFEST_DIR),
            Self::MissingOutDir => f.write_str(MISSING_OUT_DIR),
            Self::MissingCli { bin, source } => write!(
                f,
                "`{}` was not found ({source}); install the `sofi` CLI with `cargo binstall sofi-cli` or set `SOFI_BIN` to its path for a CLI release built against sofi {}",
                bin.display(),
                crate::VERSION
            ),
            Self::Spawn { bin, source } => write!(f, "failed to run `{}`: {source}", bin.display()),
            Self::Failed { bin, status, stderr } => write_failed(f, bin, *status, stderr),
            Self::Io(source) => write!(f, "failed to forward build output: {source}"),
        }
    }
}

fn write_failed(
    f: &mut fmt::Formatter<'_>,
    bin: &Path,
    status: ExitStatus,
    stderr: &str,
) -> fmt::Result {
    let detail = stderr.trim();
    if detail.is_empty() {
        return write!(f, "`{}` build failed ({status})", bin.display());
    }
    write!(f, "`{}` build failed ({status}): {detail}", bin.display())?;
    if stderr.contains("unexpected argument '--axum'")
        || stderr.contains("unrecognized subcommand 'build'")
    {
        write!(
            f,
            "; install a CLI release built against sofi {} with `cargo binstall sofi-cli` or set `SOFI_BIN`",
            crate::VERSION
        )?;
    }
    Ok(())
}

// Rust reports a build script's `main() -> Result` using Debug; show the actionable message.
impl fmt::Debug for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl error::Error for BuildError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        use BuildError::{Failed, Io, MissingCli, MissingOutDir, Spawn};
        match self {
            Io(source) | MissingCli { source, .. } | Spawn { source, .. } => Some(source),
            MissingOutDir | Self::MissingManifestDir | Failed { .. } => None,
        }
    }
}

/// Runs `sofi build --workspace <workspace_root> --out-dir <OUT_DIR> --emit-cargo-rerun`
/// and forwards Cargo warnings and rebuild directives. No web framework is required.
///
/// Honors `SOFI_BIN` when set and non-empty, otherwise invokes `"sofi"` from `PATH`.
///
/// # Errors
///
/// Returns [`BuildError::MissingOutDir`] when `OUT_DIR` is unset or empty,
/// [`BuildError::MissingCli`] when the CLI binary cannot be found (suggesting
/// `cargo binstall sofi-cli`), [`BuildError::Spawn`] when spawning fails,
/// [`BuildError::Failed`] when `sofi build` exits unsuccessfully, or
/// [`BuildError::Io`] when process output cannot be decoded or forwarded.
///
/// # Examples
///
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync_at(std::path::Path::new("."))
/// }
/// ```
pub fn sync_at(workspace_root: &Path) -> Result<(), BuildError> {
    delegate(workspace_root, Mode::Plain)
}

/// Generates the bundle plus an Axum 0.8 router using `sofi build --axum`.
///
/// Add Axum to the application, not to the build dependencies. The generated
/// `router` includes live reload only with debug assertions enabled.
///
/// # Errors
/// Returns the same errors as [`sync_at`], including [`BuildError::Failed`]
/// if the installed CLI does not support `--axum`.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync_axum_at(std::path::Path::new("."))
/// }
/// ```
pub fn sync_axum_at(workspace_root: &Path) -> Result<(), BuildError> {
    delegate(workspace_root, Mode::Axum)
}

#[derive(Clone, Copy)]
enum Mode {
    Plain,
    Axum,
}

fn delegate(workspace_root: &Path, mode: Mode) -> Result<(), BuildError> {
    let out_dir = build_host::env_path("OUT_DIR").ok_or(BuildError::MissingOutDir)?;
    let bin = build_host::env_path("SOFI_BIN").unwrap_or_else(|| PathBuf::from("sofi"));
    sync_to_writer((workspace_root, &out_dir), &bin, mode, &mut build_host::cargo_output())
}

fn sync_to_writer(
    (workspace_root, out_dir): (&Path, &Path),
    bin: &Path,
    mode: Mode,
    stdout: &mut impl io::Write,
) -> Result<(), BuildError> {
    let output = build_host::run_cli(bin, workspace_root, out_dir, matches!(mode, Mode::Axum))
        .map_err(|source| spawn_error(bin, source))?;
    if !output.status.success() {
        let stderr =
            String::from_utf8(output.stderr).map_err(io::Error::other).map_err(BuildError::Io)?;
        return Err(BuildError::Failed { bin: bin.to_path_buf(), status: output.status, stderr });
    }
    forward(bin, stdout, &output.stdout).map_err(BuildError::Io)
}

fn forward(bin: &Path, stdout: &mut impl io::Write, bytes: &[u8]) -> io::Result<()> {
    writeln!(stdout, "cargo:rerun-if-env-changed=SOFI_BIN")?;
    if bin.components().count() == 1 {
        writeln!(stdout, "cargo:rerun-if-env-changed=PATH")?;
        return stdout.write_all(bytes);
    }
    // Also watch an explicit wrapper or symlink, which may not be the running CLI.
    let watch = format!("cargo:rerun-if-changed={}", build_host::watch_path(bin)?);
    if !bytes.split(|&b| b == b'\n').any(|line| line == watch.as_bytes()) {
        writeln!(stdout, "{watch}")?;
    }
    stdout.write_all(bytes)
}

fn spawn_error(bin: &Path, source: io::Error) -> BuildError {
    if source.kind() == io::ErrorKind::NotFound {
        BuildError::MissingCli { bin: bin.to_path_buf(), source }
    } else {
        BuildError::Spawn { bin: bin.to_path_buf(), source }
    }
}

/// Builds the plain bundle for the current package into `OUT_DIR`.
///
/// # Errors
/// Returns [`BuildError`] for missing Cargo variables or a failed CLI invocation.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync()
/// }
/// ```
pub fn sync() -> Result<(), BuildError> {
    let root = build_host::env_path("CARGO_MANIFEST_DIR").ok_or(BuildError::MissingManifestDir)?;
    sync_at(&root)
}

/// Builds the axum bundle for the current package into `OUT_DIR`.
///
/// # Errors
/// Returns [`BuildError`] for missing Cargo variables or a failed CLI invocation.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync_axum()
/// }
/// ```
pub fn sync_axum() -> Result<(), BuildError> {
    let root = build_host::env_path("CARGO_MANIFEST_DIR").ok_or(BuildError::MissingManifestDir)?;
    sync_axum_at(&root)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::build::{BuildError, Mode, sync_at, sync_to_writer};

    #[test]
    fn missing_out_dir_returns_clear_error() {
        let temp = tempfile::tempdir().unwrap();
        let status = crate::build_host::test_command()
            .args(["--exact", "--ignored", "build::tests::check_missing_out_dir"])
            .env_remove("OUT_DIR")
            .current_dir(temp.path())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "run in a child process with OUT_DIR unset"]
    fn check_missing_out_dir() {
        let err = sync_at(Path::new(".")).unwrap_err();
        assert!(matches!(err, BuildError::MissingOutDir), "{err}");
        assert!(err.to_string().contains("OUT_DIR"), "{err}");
    }

    #[test]
    fn missing_sofi_bin_mentions_cargo_binstall_sofi_cli() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("definitely-missing-sofi-binary");
        let mut stdout = Vec::new();
        let err = sync_to_writer(
            (temp.path(), &temp.path().join("out")),
            &missing,
            Mode::Plain,
            &mut stdout,
        )
        .unwrap_err();
        assert!(matches!(err, BuildError::MissingCli { .. }), "{err}");
        let text = err.to_string();
        assert!(text.contains("cargo binstall sofi-cli"), "{text}");
        assert!(!text.contains(&format!("--version '={}'", crate::VERSION)), "{text}");
        assert!(format!("{err:?}").contains("cargo binstall sofi-cli"), "{err:?}");
        assert_eq!(stdout, b"");
    }

    #[test]
    fn sync_at_respects_missing_sofi_bin_env() {
        let temp = tempfile::tempdir().unwrap();
        let status = crate::build_host::test_command()
            .args(["--exact", "--ignored", "build::tests::check_missing_sofi_bin_env"])
            .env("OUT_DIR", temp.path().join("out"))
            .env("SOFI_BIN", temp.path().join("no-such-sofi"))
            .current_dir(temp.path())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "run in a child process with SOFI_BIN pointing to a missing binary"]
    fn check_missing_sofi_bin_env() {
        let err = sync_at(Path::new(".")).unwrap_err();
        assert!(matches!(err, BuildError::MissingCli { .. }), "{err}");
        assert!(err.to_string().contains("cargo binstall sofi-cli"), "{err}");
    }
}
