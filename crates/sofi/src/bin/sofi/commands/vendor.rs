//! `sofi vendor`: the files the generated import map reaches, from the cache
//! and the library, into a directory a web server serves.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use sofi_core::{Cache, is_type_only};

use crate::{
    dependencies::{
        config_file::{self, Pin},
        fetch::locked,
        program::Error,
        types::{PackageName, Version},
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
    /// The directory to write `<name>@<version>/...` into, for example `static/vendor`
    dir: PathBuf,
    /// The library's custom-elements.json; its package-lock.json is the nearest one above it [default: the path libraries and the `[pins]` of the config file]
    #[arg(long)]
    manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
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
fn cached(cache: &Cache, name: &PackageName, pin: &Pin) -> Result<PathBuf, Error> {
    cache
        .package(name.as_str(), &pin.version.to_string())
        .filter(|from| from.verified(pin.integrity.as_str()))
        .map(|from| from.path().to_path_buf())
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
    let source = std::fs::read(file).map_err(|error| {
        std::io::Error::new(error.kind(), format!("{}: {error}", file.display()))
    })?;
    if std::fs::read(&target).is_ok_and(|current| current == source) {
        return Ok(0);
    }
    target
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(file, &target))
        .map(|_| 1)
}

/// The library's `name@version` from the package.json in `root`; `None` when
/// it has none, an error when its name or version is not one, because the
/// label becomes a path under the vendor directory.
fn library(root: &Path) -> Result<Option<(PathBuf, String)>, Error> {
    let path = root.join("package.json");
    let value: Option<serde_json::Value> =
        std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok());
    let field = |key| value.as_ref().and_then(|value| value.get(key)?.as_str());
    let (Some(name), Some(version)) = (field("name"), field("version")) else {
        return Ok(None);
    };
    let failed = |message: String| Error::config(&path, &message);
    PackageName::parse(name).map_err(failed)?;
    Version::parse(version).map_err(|error| failed(format!("{version}: {error}")))?;
    Ok(Some((root.to_path_buf(), format!("{name}@{version}"))))
}

/// Vendors the packages of one lock and its library into `dir`; the count of
/// files written and of type-only packages left out.
fn copy_package_files(lock: &Path, cache: &Cache, dir: &Path) -> Result<(usize, usize), Error> {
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
    let (type_only, packages): (Vec<_>, Vec<_>) =
        packages.into_iter().partition(|(from, _)| is_type_only(from));
    let own = lock.parent().map(library).transpose()?.flatten();
    packages
        .into_iter()
        .chain(own)
        .try_fold(0, |count, (from, label)| {
            copy_tree(&from, dir, &label).map(|copied| count + copied)
        })
        .map(|copied| (copied, type_only.len()))
        .map_err(|error| failed(error.to_string()))
}

/// Copies the library in `root` to `<name>@<version>` in `dir`; the count of
/// files written.
fn vendor_library(root: &Path, dir: &Path) -> Result<usize, Error> {
    library(root)?
        .map_or(Ok(0), |(from, name)| copy_tree(&from, dir, &name))
        .map_err(|error| Error::config(root, &error))
}

/// Copies the pinned packages into `dir`, one line each, except the type-only
/// ones; how many of those it left out.
fn vendor_pins(
    pins: &BTreeMap<PackageName, Pin>,
    cache: &Cache,
    dir: &Path,
    out: &mut impl Write,
) -> Result<usize, Error> {
    let done = pins
        .iter()
        .map(|(name, pin)| vendor_pin(name, pin, cache, dir))
        .collect::<Result<Vec<_>, _>>()?;
    done.iter().flatten().for_each(|(label, copied)| note_written(out, label, *copied, dir));
    Ok(done.iter().filter(|copied| copied.is_none()).count())
}

/// Copies one pinned package; its label and the count of files written, or
/// `None` when it was left out as type-only.
fn vendor_pin(
    name: &PackageName,
    pin: &Pin,
    cache: &Cache,
    dir: &Path,
) -> Result<Option<(String, usize)>, Error> {
    let label = format!("{name}@{}", pin.version);
    let from = cached(cache, name, pin)?;
    if is_type_only(&from) {
        return Ok(None);
    }
    copy_tree(&from, dir, &label)
        .map_err(|error| Error::config(&label, &error))
        .map(|copied| Some((label, copied)))
}

/// Notes that `copied` files of `what` went to `dir`.
fn note_written(out: &mut impl Write, what: impl std::fmt::Display, copied: usize, dir: &Path) {
    // A closed stream only loses the notes, not the run.
    drop(writeln!(out, "{what}: {copied} files written to {}", dir.display()));
}

/// Notes, once, how many packages without JavaScript were left out.
fn note_skipped(out: &mut impl Write, skipped: usize) {
    if skipped == 0 {
        return;
    }
    let plural = if skipped == 1 { "" } else { "s" };
    drop(writeln!(out, "skipped {skipped} type-only package{plural}"));
}

/// Vendors the packages of the lock beside `manifest` and its library.
fn vendor_lock(
    manifest: &Path,
    cache: &Cache,
    dir: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    let lock = lock_of(manifest)?.ok_or_else(|| Error::NoLock {
        dir: manifest.parent().unwrap_or_else(|| Path::new("")).to_owned(),
    })?;
    copy_package_files(&lock, cache, dir).map(|(copied, skipped)| {
        note_written(out, lock.display(), copied, dir);
        note_skipped(out, skipped);
    })
}

/// Vendors the libraries and pins of the config file at `config`.
fn vendor_config(
    config: &Path,
    cache: &Cache,
    dir: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    let (libraries, pins) = inputs(config)?;
    libraries.iter().try_for_each(|root| {
        vendor_library(root, dir).map(|copied| note_written(out, root.display(), copied, dir))
    })?;
    vendor_pins(&pins, cache, dir, out).map(|skipped| note_skipped(out, skipped))
}

/// Runs `sofi vendor`.
pub(crate) fn run(args: &Vendor, out: &mut impl Write) -> Result<(), Error> {
    let cache = cache_dir(args.cache.as_ref())?;
    match &args.manifest {
        Some(manifest) => vendor_lock(manifest, &cache, &args.dir, out),
        None => vendor_config(&args.config, &cache, &args.dir, out),
    }
}
