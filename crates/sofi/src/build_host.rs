//! Accesses the build host's environment, standard output and Rust formatter.

use std::{
    env,
    fmt::{self, Write as _},
    io::{self, Write as _},
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
};

use sofi_types::codegen::Error;

/// Locks the stream Cargo reads for build script directives.
pub(crate) fn cargo_output() -> io::StdoutLock<'static> {
    io::stdout().lock()
}

/// Preserves the distinction between an unset `OUT_DIR` and an empty path for `Codegen::run`.
pub(crate) fn out_dir() -> Result<PathBuf, Error> {
    env::var_os("OUT_DIR").map(PathBuf::from).ok_or(Error::OutDir)
}

/// Looks up a non-empty cache or project path without Unicode conversion.
#[cfg(feature = "packages")]
pub(crate) fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Locates the build script executable for the bundle fingerprint.
#[cfg(feature = "build")]
pub(crate) fn executable() -> io::Result<PathBuf> {
    env::current_exe()
}

/// Describes formatter failures carried by [`io::Error::get_ref`] in [`rustfmt_batch`].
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

impl std::error::Error for RustfmtError {}

const BOUNDARY: &str = "// __sofi_file_boundary__";

/// Formats independent sequences of generated Rust items in one process.
/// Returns `None` when rustfmt is missing. Inputs must have no inner attributes.
///
/// # Errors
/// Reports process I/O errors, invalid UTF-8 or a [`RustfmtError`].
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
