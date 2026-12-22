//! Runs `sofi build` for build-script delegation.

use std::{
    collections::BTreeSet,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use miette::MietteDiagnostic;
use sofi_core::{cli::Build, report::ExitStatus};

use crate::{presentation::Presentation, terminal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RerunOutput {
    Silent,
    CargoDirectives,
}

fn rerun_output(emit: bool) -> RerunOutput {
    if emit { RerunOutput::CargoDirectives } else { RerunOutput::Silent }
}

pub(crate) fn run(args: &Build, output: Presentation) -> ExitCode {
    match execute(args, &mut io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(diag) => {
            terminal::diagnostic(output, diag.as_ref());
            ExitCode::from(ExitStatus::Error)
        }
    }
}

fn execute(args: &Build, stdout: &mut impl Write) -> Result<(), Box<MietteDiagnostic>> {
    let out_dir = resolve_out_dir(args).ok_or_else(|| {
        Box::new(
            MietteDiagnostic::new("OUT_DIR is not set and --out-dir was not passed")
                .with_code("SOFI0507")
                .with_help("Pass --out-dir <DIR> or run under Cargo with OUT_DIR set."),
        )
    })?;
    let watches = sofi::build::sync_used_bundle_to_out_dir(
        &args.workspace,
        &out_dir,
        sofi::Cache::user().as_ref(),
    )
    .map_err(|error| {
        Box::new(MietteDiagnostic::new(error.to_string()).with_code(error.diagnostic_code()))
    })?;
    match rerun_output(args.emit_cargo_rerun) {
        RerunOutput::Silent => Ok(()),
        RerunOutput::CargoDirectives => emit_cargo_rerun(&watches, stdout).map_err(|error| {
            Box::new(MietteDiagnostic::new(error.to_string()).with_code("SOFI0505"))
        }),
    }
}

fn resolve_out_dir(args: &Build) -> Option<PathBuf> {
    args.out_dir.clone().or_else(|| {
        std::env::var_os("OUT_DIR").filter(|value| !value.is_empty()).map(PathBuf::from)
    })
}

fn emit_cargo_rerun(watches: &BTreeSet<PathBuf>, stdout: &mut impl Write) -> io::Result<()> {
    for name in ["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"] {
        writeln!(stdout, "cargo:rerun-if-env-changed={name}")?;
    }
    for path in watches {
        writeln!(stdout, "cargo:rerun-if-changed={}", watch_str(path)?)?;
    }
    Ok(())
}

fn watch_str(path: &Path) -> io::Result<&str> {
    path.to_str().filter(|s| !s.contains(['\n', '\r'])).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "Cargo watch paths must be single-line UTF-8")
    })
}
