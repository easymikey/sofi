//! Both build scripts and committed builds use the same generator.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use sofi::{
    build::{BuildError, OutputMode, sync_bundle},
    cli_files::unchanged,
};

use crate::{
    cli::Build,
    dependencies,
    error::Error,
    presentation::Output,
    shell::{commit::at, is_offline_env},
};

pub(crate) fn run(
    args: &Build,
    output: Output,
    stdout: &mut impl Write,
) -> Result<ExitCode, Error> {
    let destination = args
        .out_dir
        .clone()
        .or_else(|| std::env::var_os("OUT_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| args.workspace.join("sofi-out"));
    let scratch =
        args.output.check.then(tempfile::tempdir).transpose().map_err(at(&destination))?;
    let out = scratch.as_ref().map(tempfile::TempDir::path).unwrap_or(&destination);
    let mode = if args.axum { OutputMode::Axum } else { OutputMode::Plain };
    let mut generate = || {
        sync_bundle(
            &args.workspace,
            out,
            mode,
            args.output.emit_cargo_rerun.then_some(&mut *stdout),
        )
    };
    match generate() {
        Err(BuildError::MissingPackage(_)) if !args.offline && !is_offline_env() => {
            dependencies::fetch(args.workspace.join("sofi.toml"), output.verbose)?;
            generate()?;
        }
        result => result?,
    }
    if args.output.emit_cargo_rerun {
        tool_directives(stdout)?;
    }
    if args.output.check && !matches_output(out, &destination, true)? {
        output
            .status(stdout, format_args!("generated files differ in {}", destination.display()))?;
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

// The generator fingerprint records absolute paths, including the temporary directory.
// Compare the actual module and every asset instead.
fn matches_output(expected: &Path, destination: &Path, root: bool) -> Result<bool, Error> {
    fs::read_dir(expected).map_err(at(expected))?.try_fold(true, |same, entry| {
        Ok(same && matches_entry(&entry.map_err(at(expected))?, destination, root)?)
    })
}

fn matches_entry(entry: &fs::DirEntry, destination: &Path, root: bool) -> Result<bool, Error> {
    if root && entry.file_name() == "sofi-fingerprint.txt" {
        return Ok(true);
    }
    let path = destination.join(entry.file_name());
    let actual = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(at(&path)(error)),
    };
    let source = entry.path();
    if entry.file_type().map_err(at(&source))?.is_dir() {
        return Ok(actual.is_dir() && matches_output(&source, &path, false)?);
    }
    Ok(actual.is_file()
        && unchanged(&path, &fs::read(&source).map_err(at(&source))?).map_err(at(&path))?)
}

fn tool_directives(stdout: &mut impl Write) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let path = exe.to_str().filter(|s| !s.contains(['\n', '\r'])).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "Cargo watch paths must be single-line UTF-8")
    })?;
    writeln!(stdout, "cargo:rerun-if-changed={path}")?;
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
