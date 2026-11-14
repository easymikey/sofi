//! `sofi vendor`: the files the generated import map reaches, from the cache
//! and the library, into a directory a web server serves.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use crate::{
    dependencies::{
        config_file::{self, Pin},
        fetch::locked,
        program::Error,
        types::PackageName,
    },
    shell::{cache_dir, lock_of},
};

/// The library directories of the path dependencies and the pins of the
/// config file.
fn inputs(config_path: &Path) -> Result<config_file::FetchInputs, Error> {
    let text =
        std::fs::read_to_string(config_path).map_err(|error| Error::config(config_path, &error))?;
    config_file::fetch_inputs(config_path, &text).map_err(Error::Problems)
}

/// Extensions a browser loads from a package; sources, declarations, source
/// maps, docs and tests stay behind.
const SERVED: &[&str] = &["js", "mjs", "cjs", "json", "css", "wasm"];

/// Directories that hold no runtime file.
const SKIPPED: &[&str] = &["node_modules", "test", "tests", "docs", "__tests__"];

#[derive(Debug, clap::Args)]
pub(crate) struct Vendor {
    /// The directory to write `<name>@<version>/...` into.
    dir: PathBuf,
    /// The library's custom-elements.json; its package-lock.json is the
    /// nearest one above it. Default: the path libraries and the `[pins]` of
    /// the config file.
    #[arg(long)]
    manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// The cache to read packages from; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
}

/// The files under `dir` a browser may need, without following symlinks or
/// entering `vendor`, the canonical directory being written.
fn files(dir: &Path, vendor: Option<&Path>) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| entry_files(&entry, vendor))
        .collect()
}

/// The served files of one directory `entry`: itself, or those under it.
fn entry_files(entry: &std::fs::DirEntry, vendor: Option<&Path>) -> Vec<PathBuf> {
    let path = entry.path();
    let kind = entry.file_type().ok();
    let skipped = entry.file_name().to_str().is_some_and(|name| SKIPPED.contains(&name))
        || vendor
            .is_some_and(|vendor| std::fs::canonicalize(&path).is_ok_and(|real| real == vendor));
    let served =
        path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| SERVED.contains(&ext));
    if kind.is_some_and(|kind| kind.is_dir()) && !skipped {
        files(&path, vendor)
    } else if kind.is_some_and(|kind| kind.is_file()) && served {
        vec![path]
    } else {
        Vec::new()
    }
}

/// Copies the served files of `from` to `label` in `dir`, leaving those that
/// are already equal; the count of files written.
fn copy_tree(from: &Path, dir: &Path, label: &str) -> std::io::Result<usize> {
    let to = dir.join(label);
    // A vendor directory inside a library would otherwise be copied into itself.
    let vendor = std::fs::canonicalize(dir).ok();
    files(from, vendor.as_deref())
        .iter()
        .try_fold(0, |count, file| copy_file(file, from, &to).map(|copied| count + copied))
}

/// The directory in `cache` of `name` at `pin`, unless the cache lacks it or
/// holds another tarball than the pin's integrity names.
fn cached(cache: &Path, name: &PackageName, pin: &Pin) -> Result<PathBuf, Error> {
    sofi_core::package_dir(cache, name.as_str(), &pin.version.to_string())
        .filter(|from| sofi_core::is_verified(from, pin.integrity.as_str()))
        .ok_or_else(|| Error::Package {
            name: name.clone(),
            version: pin.version.clone(),
            message: "not in the cache; run `sofi fetch`".to_owned(),
        })
}

/// Copies `file` of `from` to its place under `to` unless it is equal there;
/// how many files that wrote.
fn copy_file(file: &Path, from: &Path, to: &Path) -> std::io::Result<usize> {
    let target = file.strip_prefix(from).map_or_else(|_| to.to_path_buf(), |rel| to.join(rel));
    if std::fs::read(&target).ok() == std::fs::read(file).ok() {
        return Ok(0);
    }
    target
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(file, &target))
        .map(|_| 1)
}

/// The library's `name@version` from the package.json in `root`.
fn library(root: &Path) -> Option<(PathBuf, String)> {
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).ok()?).ok()?;
    let name = value.get("name")?.as_str()?;
    let version = value.get("version")?.as_str()?;
    Some((root.to_path_buf(), format!("{name}@{version}")))
}

/// Vendors the packages of one lock and its library into `dir`.
fn copy_package_files(lock: &Path, cache: &Path, dir: &Path) -> Result<usize, Error> {
    let failed = |message: String| Error::config(lock, &message);
    let value = std::fs::read_to_string(lock)
        .map_err(|error| failed(error.to_string()))
        .and_then(|text| serde_json::from_str(&text).map_err(|error| failed(error.to_string())))?;
    let packages = locked(&value)
        .into_iter()
        .map(|entry| {
            let (package, _) = entry?;
            cached(cache, &package.name, &package.pin)
                .map(|from| (from, format!("{}@{}", package.name, package.pin.version)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    packages
        .into_iter()
        .chain(lock.parent().and_then(library))
        .try_fold(0, |count, (from, label)| {
            copy_tree(&from, dir, &label).map(|copied| count + copied)
        })
        .map_err(|error| failed(error.to_string()))
}

/// Copies the library in `root` to `<name>@<version>` in `dir`; the count of
/// files written.
fn vendor_library(root: &Path, dir: &Path) -> Result<usize, Error> {
    library(root)
        .map_or(Ok(0), |(from, name)| copy_tree(&from, dir, &name))
        .map_err(|error| Error::config(root, &error))
}

/// Copies the pinned packages into `dir`, one line each.
fn vendor_pins(
    pins: &BTreeMap<PackageName, Pin>,
    cache: &Path,
    dir: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    pins.iter().try_for_each(|(name, pin)| {
        let label = format!("{name}@{}", pin.version);
        let from = cached(cache, name, pin)?;
        copy_tree(&from, dir, &label)
            .map_err(|error| Error::config(&label, &error))
            .map(|copied| note_written(out, &label, copied, dir))
    })
}

/// Notes that `copied` files of `what` went to `dir`.
fn note_written(out: &mut impl Write, what: impl std::fmt::Display, copied: usize, dir: &Path) {
    // A closed stream only loses the notes, not the run.
    drop(writeln!(out, "{what}: {copied} files written to {}", dir.display()));
}

/// Vendors the packages of the lock beside `manifest` and its library.
fn vendor_lock(
    manifest: &Path,
    cache: &Path,
    dir: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    let lock = lock_of(manifest)?.ok_or_else(|| Error::NoLock {
        dir: manifest.parent().unwrap_or_else(|| Path::new("")).to_owned(),
    })?;
    copy_package_files(&lock, cache, dir)
        .map(|copied| note_written(out, lock.display(), copied, dir))
}

/// Vendors the libraries and pins of the config file at `config`.
fn vendor_config(
    config: &Path,
    cache: &Path,
    dir: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    let (libraries, pins) = inputs(config)?;
    libraries.iter().try_for_each(|root| {
        vendor_library(root, dir).map(|copied| note_written(out, root.display(), copied, dir))
    })?;
    vendor_pins(&pins, cache, dir, out)
}

/// Runs `sofi vendor`.
pub(crate) fn run(args: &Vendor, out: &mut impl Write) -> Result<(), Error> {
    let cache = cache_dir(args.cache.as_ref())?;
    match &args.manifest {
        Some(manifest) => vendor_lock(manifest, &cache, &args.dir, out),
        None => vendor_config(&args.config, &cache, &args.dir, out),
    }
}
