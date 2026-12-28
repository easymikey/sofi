//! Accesses the build host's environment, standard output and Rust formatter.

use std::{env, path::PathBuf};
#[cfg(feature = "codegen")]
use std::{
    fmt::{self, Write as _},
    io::{self, Write as _},
    process::{Command, ExitStatus, Stdio},
};

#[cfg(feature = "codegen")]
use sofi_types::codegen::Error;

/// Locks the stream Cargo reads for build script directives.
#[cfg(feature = "codegen")]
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

/// Describes formatter failures carried by [`io::Error::get_ref`] in [`rustfmt_batch`].
#[cfg(feature = "codegen")]
#[derive(Debug)]
enum RustfmtError {
    /// The child did not provide the requested input pipe.
    MissingStdin,
    /// The child exited unsuccessfully.
    Exit {
        /// The operating system's exit status.
        status: ExitStatus,
        /// The formatter's diagnostic output.
        stderr: String,
    },
    /// The formatted text no longer splits into one result per input.
    FileCount {
        /// Number of input files.
        expected: usize,
        /// Number of output files.
        actual: usize,
    },
}

#[cfg(feature = "codegen")]
impl fmt::Display for RustfmtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingStdin => f.write_str("missing rustfmt stdin"),
            Self::Exit { status, stderr } => write!(f, "rustfmt {status}: {stderr}"),
            Self::FileCount { expected, actual } => write!(
                f,
                "rustfmt changed generated file boundaries: expected {expected} files, got {actual}"
            ),
        }
    }
}

#[cfg(feature = "codegen")]
impl std::error::Error for RustfmtError {}

#[cfg(feature = "codegen")]
const BOUNDARY: &str = "// __sofi_file_boundary__";

#[cfg(feature = "codegen")]
pub(crate) fn rustfmt_batch(
    files: impl IntoIterator<Item = String>,
) -> io::Result<Option<Vec<String>>> {
    // Stdin honors the caller's configuration without following modules or hitting argument limits.
    let mut files = files.into_iter();
    let Some(first) = files.next() else { return Ok(Some(Vec::new())) };
    let (input, count) = files.try_fold((first, 1_usize), |(mut input, count), file| {
        // Blank lines isolate import groups across files.
        write!(input, "\n\n{BOUNDARY}\n\n{file}").map_err(io::Error::other)?;
        Ok::<_, io::Error>((input, count.checked_add(1).ok_or(io::ErrorKind::FileTooLarge)?))
    })?;
    run_rustfmt(&input)?.map(|output| split_files(output, count)).transpose()
}

#[cfg(feature = "codegen")]
fn split_files(output: String, count: usize) -> io::Result<Vec<String>> {
    if count == 1 {
        return Ok(vec![output]);
    }
    let newline = if output.ends_with("\r\n") { "\r\n" } else { "\n" };
    let separator = format!("{newline}{BOUNDARY}{newline}");
    let result: Vec<_> = output
        .split(&separator)
        .map(|part| format!("{}{newline}", part.trim_matches(['\r', '\n'])))
        .collect();
    if result.len() != count {
        return Err(io::Error::other(RustfmtError::FileCount {
            expected: count,
            actual: result.len(),
        }));
    }
    Ok(result)
}

#[cfg(feature = "codegen")]
fn run_rustfmt(code: &str) -> io::Result<Option<String>> {
    let mut child = match Command::new("rustfmt")
        .args(["--emit", "stdout", "--edition", "2024"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let written = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other(RustfmtError::MissingStdin))
        .and_then(|mut stdin| stdin.write_all(code.as_bytes()));
    // A formatter diagnostic is more useful than a broken pipe after early exit.
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other(RustfmtError::Exit {
            status: output.status,
            stderr: String::from_utf8(output.stderr).map_err(io::Error::other)?,
        }));
    }
    written?;
    String::from_utf8(output.stdout).map(Some).map_err(io::Error::other)
}

#[cfg(test)]
#[cfg(feature = "codegen")]
mod tests {
    use crate::build_host::{BOUNDARY, RustfmtError, rustfmt_batch, split_files};

    fn has_exit_diagnostic(error: &std::io::Error) -> bool {
        match error.get_ref().and_then(|cause| cause.downcast_ref::<RustfmtError>()) {
            Some(RustfmtError::Exit { status, stderr }) => !status.success() && !stderr.is_empty(),
            Some(RustfmtError::MissingStdin | RustfmtError::FileCount { .. }) | None => false,
        }
    }

    #[test]
    fn formatter_rejection_keeps_the_exit_status_and_stderr() {
        let rejection = rustfmt_batch([String::from("fn invalid(")]).transpose();
        assert!(rejection.is_none_or(|result| has_exit_diagnostic(&result.unwrap_err())));
    }

    #[test]
    fn lost_boundaries_reject_the_batch_with_both_file_counts() {
        let error = split_files("fn a() {}\nfn b() {}\n".to_owned(), 2).unwrap_err();
        assert!(matches!(
            error.get_ref().and_then(|cause| cause.downcast_ref::<RustfmtError>()),
            Some(RustfmtError::FileCount { expected: 2, actual: 1 })
        ));
    }

    #[test]
    fn splitting_a_batch_preserves_crlf_in_each_file() {
        let output = ["fn a() {}\r\n\r\n", BOUNDARY, "\r\n\r\nfn b() {}\r\n"].concat();
        assert_eq!(split_files(output, 2).unwrap(), ["fn a() {}\r\n", "fn b() {}\r\n"]);
    }
}
