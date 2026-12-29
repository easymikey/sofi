//! Accesses the build host's environment, standard output and companion CLI.

use std::{env, io, path::PathBuf, process::Command};

#[cfg(feature = "codegen")]
use sofi_types::codegen::Error;

#[cfg(not(feature = "build"))]
pub(crate) use std::process::ExitStatus;

#[cfg(not(feature = "build"))]
pub(crate) fn run_cli(
    bin: &std::path::Path,
    workspace_root: &std::path::Path,
    out_dir: &std::path::Path,
    axum: bool,
) -> io::Result<std::process::Output> {
    let mut command = Command::new(bin);
    command
        .arg("build")
        .arg("--workspace")
        .arg(workspace_root)
        .arg("--out-dir")
        .arg(out_dir)
        .arg("--emit-cargo-rerun")
        .env("SOFI_BUILD_VERSION", crate::VERSION);
    if axum {
        command.arg("--axum");
    }
    command.output()
}

#[cfg(all(test, not(feature = "build")))]
pub(crate) fn test_command() -> Command {
    Command::new(env::current_exe().unwrap())
}

/// Locks the stream Cargo reads for build script directives.
pub(crate) fn cargo_output() -> io::StdoutLock<'static> {
    io::stdout().lock()
}

/// Preserves the distinction between an unset `OUT_DIR` and an empty path for `Codegen::run`.
#[cfg(feature = "codegen")]
pub(crate) fn out_dir() -> Result<PathBuf, Error> {
    env::var_os("OUT_DIR").map(PathBuf::from).ok_or(Error::OutDir)
}

/// Looks up a non-empty cache or project path without Unicode conversion.
pub(crate) fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub(crate) fn watch_path(path: &std::path::Path) -> io::Result<&str> {
    path.to_str().filter(|s| !s.contains(['\n', '\r'])).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "Cargo watch paths must be single-line UTF-8")
    })
}

/// Locates the build script executable for the bundle fingerprint.
#[cfg(feature = "build")]
pub(crate) fn executable() -> io::Result<PathBuf> {
    env::current_exe()
}

/// Outcome of trying to populate missing pinned packages with the `sofi` CLI.
#[cfg(feature = "build")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FetchAttempt {
    /// Network downloads are disabled by environment configuration.
    Offline,
    /// The `sofi` CLI binary could not be found.
    MissingCli,
    /// `sofi fetch` succeeded.
    Fetched,
    /// `sofi fetch` exited unsuccessfully with diagnostic output.
    Failed(String),
}

/// Reports whether `CARGO_NET_OFFLINE` or `SOFI_OFFLINE` disables network access.
///
/// # Examples
/// ```
/// let _offline = sofi::cli_files::is_offline_env();
/// ```
#[cfg(feature = "build")]
#[must_use]
pub fn is_offline_env() -> bool {
    let is_set = |value: std::ffi::OsString| {
        value == "1" || value.to_str().is_some_and(|text| text.eq_ignore_ascii_case("true"))
    };
    ["CARGO_NET_OFFLINE", "SOFI_OFFLINE"]
        .into_iter()
        .any(|name| env::var_os(name).is_some_and(is_set))
}

/// Runs `sofi --quiet fetch --config <config>` in `root` when online.
#[cfg(feature = "build")]
pub(crate) fn fetch_pinned_packages(
    root: &std::path::Path,
    config: &std::path::Path,
) -> io::Result<FetchAttempt> {
    if is_offline_env() {
        return Ok(FetchAttempt::Offline);
    }
    let bin = env_path("SOFI_BIN").unwrap_or_else(|| PathBuf::from("sofi"));
    let output = match Command::new(&bin)
        .args(["--quiet", "fetch", "--config"])
        .arg(config)
        .current_dir(root)
        .output()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(FetchAttempt::MissingCli);
        }
        result => result?,
    };
    if output.status.success() {
        return Ok(FetchAttempt::Fetched);
    }
    let detail = String::from_utf8(output.stderr)
        .map(|stderr| stderr.trim().to_owned())
        .unwrap_or_else(|_| format!("`{}` exited with {}", bin.display(), output.status));
    Ok(FetchAttempt::Failed(detail))
}
