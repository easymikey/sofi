//! Zero-dependency Cargo build-script shim that delegates to the `sofi` CLI binary.
//!
//! Downstream crates can depend on `sofi` with `default-features = false` under
//! `[build-dependencies]` and call [`sync_out_dir`] without pulling parser,
//! minifier, or codegen crates into their `Cargo.lock`.

use std::{
    env, error, fmt, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
};

/// Failure while delegating a build script run to the `sofi` CLI binary.
#[non_exhaustive]
pub enum CliBuildError {
    /// Cargo's `OUT_DIR` environment variable was unset or empty.
    MissingOutDir,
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

const MISSING_OUT_DIR: &str = "missing OUT_DIR environment variable; run from a Cargo build script";

impl fmt::Display for CliBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingOutDir => f.write_str(MISSING_OUT_DIR),
            Self::MissingCli { bin, source } => write!(
                f,
                "`{}` was not found ({source}); install the `sofi` CLI with `cargo binstall sofi-cli` or set `SOFI_BIN` to its path",
                bin.display()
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
        write!(f, "`{}` build failed ({status})", bin.display())
    } else {
        write!(f, "`{}` build failed ({status}): {detail}", bin.display())
    }
}

// Rust reports a build script's `main() -> Result` using Debug; show the actionable message.
impl fmt::Debug for CliBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl error::Error for CliBuildError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        error_source(self)
    }
}

fn error_source(err: &CliBuildError) -> Option<&(dyn error::Error + 'static)> {
    match err {
        CliBuildError::MissingCli { source, .. }
        | CliBuildError::Spawn { source, .. }
        | CliBuildError::Io(source) => Some(source),
        CliBuildError::MissingOutDir | CliBuildError::Failed { .. } => None,
    }
}

/// Runs `sofi build --workspace <workspace_root> --out-dir <OUT_DIR> --emit-cargo-rerun`
/// and forwards its Cargo `rerun-if-*` stdout lines.
///
/// Honors `SOFI_BIN` when set and non-empty, otherwise invokes `"sofi"` from `PATH`.
///
/// # Errors
///
/// Returns [`CliBuildError::MissingOutDir`] when `OUT_DIR` is unset or empty,
/// [`CliBuildError::MissingCli`] when the CLI binary cannot be found (suggesting
/// `cargo binstall sofi-cli`), [`CliBuildError::Spawn`] when spawning fails,
/// [`CliBuildError::Failed`] when `sofi build` exits unsuccessfully, or
/// [`CliBuildError::Io`] when process output cannot be decoded or forwarded.
///
/// # Examples
///
/// ```no_run
/// fn main() -> Result<(), sofi::cli_build::CliBuildError> {
///     sofi::cli_build::sync_out_dir(std::path::Path::new("."))
/// }
/// ```
pub fn sync_out_dir(workspace_root: &Path) -> Result<(), CliBuildError> {
    let out_dir = non_empty_env("OUT_DIR").ok_or(CliBuildError::MissingOutDir)?;
    let bin = non_empty_env("SOFI_BIN").unwrap_or_else(|| PathBuf::from("sofi"));
    sync_to_writer(workspace_root, &out_dir, &bin, &mut io::stdout().lock())
}

fn non_empty_env(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn sync_to_writer(
    workspace_root: &Path,
    out_dir: &Path,
    bin: &Path,
    stdout: &mut impl io::Write,
) -> Result<(), CliBuildError> {
    let output = Command::new(bin)
        .arg("build")
        .arg("--workspace")
        .arg(workspace_root)
        .arg("--out-dir")
        .arg(out_dir)
        .arg("--emit-cargo-rerun")
        .output()
        .map_err(|source| spawn_error(bin, source))?;
    if !output.status.success() {
        let stderr = String::from_utf8(output.stderr)
            .map_err(io::Error::other)
            .map_err(CliBuildError::Io)?;
        return Err(CliBuildError::Failed {
            bin: bin.to_path_buf(),
            status: output.status,
            stderr,
        });
    }
    stdout.write_all(&output.stdout).map_err(CliBuildError::Io)
}

fn spawn_error(bin: &Path, source: io::Error) -> CliBuildError {
    if source.kind() == io::ErrorKind::NotFound {
        CliBuildError::MissingCli { bin: bin.to_path_buf(), source }
    } else {
        CliBuildError::Spawn { bin: bin.to_path_buf(), source }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::cli_build::{CliBuildError, sync_out_dir, sync_to_writer};

    #[test]
    fn missing_out_dir_returns_clear_error() {
        let temp = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "cli_build::tests::check_missing_out_dir"])
            .env_remove("OUT_DIR")
            .current_dir(temp.path())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "run in a child process with OUT_DIR unset"]
    fn check_missing_out_dir() {
        let err = sync_out_dir(Path::new(".")).unwrap_err();
        assert!(matches!(err, CliBuildError::MissingOutDir), "{err}");
        assert!(err.to_string().contains("OUT_DIR"), "{err}");
    }

    #[test]
    fn missing_sofi_bin_mentions_cargo_binstall_sofi_cli() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("definitely-missing-sofi-binary");
        let mut stdout = Vec::new();
        let err = sync_to_writer(temp.path(), &temp.path().join("out"), &missing, &mut stdout)
            .unwrap_err();
        assert!(matches!(err, CliBuildError::MissingCli { .. }), "{err}");
        let text = err.to_string();
        assert!(text.contains("cargo binstall sofi-cli"), "{text}");
        assert!(format!("{err:?}").contains("cargo binstall sofi-cli"), "{err:?}");
        assert_eq!(stdout, b"");
    }

    #[test]
    fn sync_out_dir_respects_missing_sofi_bin_env() {
        let temp = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "cli_build::tests::check_missing_sofi_bin_env"])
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
        let err = sync_out_dir(Path::new(".")).unwrap_err();
        assert!(matches!(err, CliBuildError::MissingCli { .. }), "{err}");
        assert!(err.to_string().contains("cargo binstall sofi-cli"), "{err}");
    }
}
