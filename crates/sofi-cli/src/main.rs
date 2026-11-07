//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use sofi_core::Error;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write a Rust module for each custom-elements.json.
    #[command(after_help = "Examples:
  sofi gen custom-elements.json -o src/elements.rs
  sofi gen a.json b.json -o src/generated/ --tags 'sl-*' --check")]
    Gen(Gen),
}

#[derive(Debug, clap::Args)]
struct Gen {
    /// Paths to custom-elements.json files.
    #[arg(required = true)]
    manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest.
    #[arg(short, long)]
    output: PathBuf,
    /// Directory the manifest's module paths are relative to, searched for
    /// `.d.ts` files; default: `types` in package.json next to the manifest,
    /// else the manifest's directory.
    #[arg(long)]
    package: Option<PathBuf>,
    /// Only elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    tags: Vec<String>,
    /// Skip elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    exclude_tags: Vec<String>,
    /// Write nothing; exit 1 listing outputs that differ from the generated
    /// code.
    #[arg(long)]
    check: bool,
    /// Print no diagnostics.
    #[arg(short, long)]
    quiet: bool,
}

fn main() -> ExitCode {
    let mut stderr = std::io::stderr().lock();
    // Nothing is left to report to if stderr is closed, so write errors are
    // dropped.
    match run(&Cli::parse(), &mut stderr) {
        Ok(Outcome::Clean) => ExitCode::SUCCESS,
        Ok(Outcome::Drift(paths)) => {
            for path in paths {
                if writeln!(stderr, "{}", path.display()).is_err() {
                    break;
                }
            }
            ExitCode::FAILURE
        }
        Err(error) => {
            if writeln!(stderr, "sofi: {error}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::FAILURE
        }
    }
}

/// How a run ended without an error.
#[derive(Debug)]
enum Outcome {
    Clean,
    /// `--check` found these outputs out of date.
    Drift(Vec<PathBuf>),
}

/// An error of the run itself, before core is reached.
#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Core(#[from] Error),
    #[error("-o {} is a file but {count} manifests were given", path.display())]
    FileForMany { path: PathBuf, count: usize },
    #[error("{} and {} both write {}", first.display(), second.display(), output.display())]
    SameOutput {
        first: PathBuf,
        second: PathBuf,
        output: PathBuf,
    },
}

fn run(cli: &Cli, stderr: &mut impl std::io::Write) -> Result<Outcome, CliError> {
    let Command::Gen(args) = &cli.command;
    let to_file = args.output.extension().is_some_and(|ext| ext == "rs");
    if to_file && args.manifests.len() > 1 {
        return Err(CliError::FileForMany {
            path: args.output.clone(),
            count: args.manifests.len(),
        });
    }
    let mut outputs: Vec<(PathBuf, PathBuf, String)> = Vec::new();
    for manifest in &args.manifests {
        let json = read(manifest)?;
        let package_json = read(&sibling_package_json(manifest)).ok();
        let package = args
            .package
            .clone()
            .unwrap_or_else(|| package_root(manifest, package_json.as_deref()));
        let options = sofi_core::Options {
            package: Some(&package),
            tags: &args.tags,
            exclude_tags: &args.exclude_tags,
        };
        let generated =
            sofi_core::generate_with(&json, &manifest.display().to_string(), &options)?;
        if !args.quiet {
            // A closed stderr only loses the notes, not the run.
            drop(report(stderr, manifest, &generated));
        }
        let output = if to_file {
            args.output.clone()
        } else {
            args.output
                .join(module_name(manifest, package_json.as_deref()))
                .with_extension("rs")
        };
        if let Some((first, ..)) = outputs.iter().find(|(_, path, _)| *path == output) {
            return Err(CliError::SameOutput {
                first: first.clone(),
                second: manifest.clone(),
                output,
            });
        }
        outputs.push((manifest.clone(), output, generated.code));
    }
    if args.check {
        let drift = outputs
            .into_iter()
            .filter(|(_, path, code)| {
                std::fs::read_to_string(path).ok().as_ref() != Some(code)
            })
            .map(|(_, path, _)| path)
            .collect::<Vec<_>>();
        return Ok(if drift.is_empty() {
            Outcome::Clean
        } else {
            Outcome::Drift(drift)
        });
    }
    if !to_file {
        std::fs::create_dir_all(&args.output).map_err(|source| Error::Write {
            path: args.output.clone(),
            source,
        })?;
    }
    for (_, path, code) in outputs {
        std::fs::write(&path, code).map_err(|source| Error::Write { path, source })?;
    }
    Ok(Outcome::Clean)
}

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|source| Error::Read {
        path: path.to_path_buf(),
        source,
    })
}

/// One stderr line per diagnostic.
fn report(
    stderr: &mut impl std::io::Write,
    manifest: &Path,
    generated: &sofi_core::Generated,
) -> std::io::Result<()> {
    for duplicate in &generated.duplicates {
        writeln!(
            stderr,
            "sofi: {}: duplicate tag <{}> in {}, keeping the first",
            manifest.display(),
            duplicate.tag,
            duplicate.module
        )?;
    }
    if generated.unknown > 0 {
        writeln!(
            stderr,
            "sofi: {}: {} attributes and properties typed Unknown",
            manifest.display(),
            generated.unknown
        )?;
    }
    Ok(())
}

fn manifest_dir(manifest: &Path) -> PathBuf {
    manifest
        .parent()
        .map_or_else(PathBuf::new, Path::to_path_buf)
}

fn sibling_package_json(manifest: &Path) -> PathBuf {
    manifest_dir(manifest).join("package.json")
}

/// A string field of package.json.
fn package_field(package_json: Option<&str>, keys: &[&str]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(package_json?).ok()?;
    keys.iter()
        .find_map(|key| value.get(key)?.as_str().map(str::to_owned))
}

/// The directory of package.json's `types`/`typings` file, else the
/// manifest's directory.
fn package_root(manifest: &Path, package_json: Option<&str>) -> PathBuf {
    let dir = manifest_dir(manifest);
    package_field(package_json, &["types", "typings"])
        .and_then(|types| dir.join(types).parent().map(Path::to_path_buf))
        .unwrap_or(dir)
}

/// The output file stem: package.json `name` without its scope, else the
/// manifest's file stem, as a Rust module name.
fn module_name(manifest: &Path, package_json: Option<&str>) -> String {
    let name = package_field(package_json, &["name"])
        .and_then(|name| name.rsplit('/').next().map(str::to_owned))
        .or_else(|| {
            manifest
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}
