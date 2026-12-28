//! Runs `sofi build` for build-script delegation.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use crate::cli::Build;
use miette::MietteDiagnostic;
use sofi_core::report::ExitStatus;

use crate::{presentation::Presentation, terminal};

enum BuildRunError {
    Diagnostic(Box<MietteDiagnostic>),
    Reported(ExitCode),
}

pub(crate) fn run(args: &Build, output: Presentation) -> ExitCode {
    match execute(args, output, &mut io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(BuildRunError::Diagnostic(diag)) => {
            terminal::diagnostic(output, diag.as_ref());
            ExitCode::from(ExitStatus::Error)
        }
        Err(BuildRunError::Reported(code)) => code,
    }
}

fn execute(
    args: &Build,
    output: Presentation,
    stdout: &mut impl Write,
) -> Result<(), BuildRunError> {
    let out_dir = resolve_out_dir(args).ok_or_else(missing_out_dir)?;
    let mode =
        if args.axum { sofi::build::OutputMode::Axum } else { sofi::build::OutputMode::Plain };
    sync_with_fetch_fallback((args, &out_dir), mode, output, stdout)?;
    if !args.emit_cargo_rerun {
        return Ok(());
    }
    tool_directives(stdout).map_err(|error| {
        BuildRunError::Diagnostic(Box::new(
            MietteDiagnostic::new(error.to_string()).with_code("SOFI0505"),
        ))
    })
}

fn sync_with_fetch_fallback(
    (args, out_dir): (&Build, &Path),
    mode: sofi::build::OutputMode,
    output: Presentation,
    stdout: &mut impl Write,
) -> Result<(), BuildRunError> {
    let cargo = args.emit_cargo_rerun.then_some(&mut *stdout);
    let Err(err) = sofi::build::sync_bundle(&args.workspace, out_dir, mode, cargo) else {
        return Ok(());
    };
    if !matches!(err, sofi::build::BuildError::MissingPackage(_))
        || sofi::cli_files::is_offline_env()
    {
        return Err(build_error_diagnostic(&err));
    }
    crate::fetch_for_build(&args.workspace, output).map_err(BuildRunError::Reported)?;
    let retry_cargo = args.emit_cargo_rerun.then_some(&mut *stdout);
    sofi::build::sync_bundle(&args.workspace, out_dir, mode, retry_cargo)
        .map_err(|retry_err| build_error_diagnostic(&retry_err))
}

fn missing_out_dir() -> BuildRunError {
    BuildRunError::Diagnostic(Box::new(
        MietteDiagnostic::new("OUT_DIR is not set and --out-dir was not passed")
            .with_code("SOFI0507")
            .with_help("Pass --out-dir <DIR> or run under Cargo with OUT_DIR set."),
    ))
}

fn build_error_diagnostic(error: &sofi::build::BuildError) -> BuildRunError {
    BuildRunError::Diagnostic(Box::new(
        MietteDiagnostic::new(error.to_string()).with_code(error.diagnostic_code()),
    ))
}

fn resolve_out_dir(args: &Build) -> Option<PathBuf> {
    args.out_dir.clone().or_else(|| {
        std::env::var_os("OUT_DIR").filter(|value| !value.is_empty()).map(PathBuf::from)
    })
}

fn tool_directives(stdout: &mut impl Write) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let path = exe.to_str().filter(|s| !s.contains(['\n', '\r'])).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "Cargo watch paths must be single-line UTF-8")
    })?;
    writeln!(stdout, "cargo:rerun-if-changed={path}")?;
    // Compare the actual generator, not the independently versioned CLI package.
    if let Ok(version) = std::env::var("SOFI_BUILD_VERSION")
        && version != sofi::VERSION
    {
        writeln!(
            stdout,
            "cargo:warning=sofi build dependency {} differs from CLI generator {}; set SOFI_BIN to a matching CLI",
            version.escape_default(),
            sofi::VERSION
        )?;
    }
    Ok(())
}
