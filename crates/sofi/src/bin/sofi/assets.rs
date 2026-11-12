//! `sofi assets`: the files the generated import map reaches, from the cache
//! and the library, into a directory a web server serves.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use crate::{
    config::Pin,
    fetch::{Error, cache_dir, inputs, lock_of, locked},
};

/// Extensions a browser loads from a package; sources, declarations, source
/// maps, docs and tests stay behind.
const SERVED: &[&str] = &["js", "mjs", "cjs", "json", "css", "wasm"];

/// Directories that hold no runtime file.
const SKIPPED: &[&str] = &["node_modules", "test", "tests", "docs", "__tests__"];

#[derive(Debug, clap::Args)]
pub(crate) struct Assets {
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

/// The files under `dir` a browser may need, without following symlinks.
fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            let name = entry.file_name();
            let kind = entry.file_type().ok();
            if kind.is_some_and(|kind| kind.is_dir()) {
                if name.to_str().is_some_and(|name| SKIPPED.contains(&name)) {
                    Vec::new()
                } else {
                    files(&path)
                }
            } else if kind.is_some_and(|kind| kind.is_file())
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| SERVED.contains(&ext))
            {
                vec![path]
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// Copies the served files of `from` to `to`, leaving those that are already
/// equal; the count of files written.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<usize> {
    files(from).iter().try_fold(0, |count, file| {
        let target = file
            .strip_prefix(from)
            .map_or_else(|_| to.to_path_buf(), |rel| to.join(rel));
        if std::fs::read(&target).ok() == std::fs::read(file).ok() {
            return Ok(count);
        }
        target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(file, &target))
            .map(|_| count + 1)
    })
}

/// The library's `name@version` from the package.json in `root`.
fn library(root: &Path) -> Option<(PathBuf, String)> {
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).ok()?)
            .ok()?;
    let name = value.get("name")?.as_str()?;
    let version = value.get("version")?.as_str()?;
    Some((root.to_path_buf(), format!("{name}@{version}")))
}

/// Vendors the packages of one lock and its library into `dir`.
fn vendor(lock: &Path, cache: &Path, dir: &Path) -> Result<usize, Error> {
    let failed = |message: String| Error::Unreadable {
        path: lock.display().to_string(),
        message,
    };
    let value = std::fs::read_to_string(lock)
        .map_err(|error| failed(error.to_string()))
        .and_then(|text| {
            serde_json::from_str(&text).map_err(|error| failed(error.to_string()))
        })?;
    let packages = locked(&value).into_iter().filter_map(|package| {
        let from = package.dir(cache)?;
        Some((
            from,
            dir.join(format!("{}@{}", package.name, package.version)),
        ))
    });
    let own = lock
        .parent()
        .and_then(library)
        .map(|(root, name)| (root, dir.join(name)));
    packages
        .chain(own)
        .try_fold(0, |count, (from, to)| {
            copy_tree(&from, &to).map(|copied| count + copied)
        })
        .map_err(|error| failed(error.to_string()))
}

/// Copies the library in `root` to `<name>@<version>` in `dir`; the count of
/// files written.
fn vendor_library(root: &Path, dir: &Path) -> Result<usize, Error> {
    library(root)
        .map_or(Ok(0), |(from, name)| copy_tree(&from, &dir.join(name)))
        .map_err(|error| Error::Unreadable {
            path: root.display().to_string(),
            message: error.to_string(),
        })
}

/// Copies the pinned packages into `dir`, one line each.
fn vendor_pins(
    pins: &BTreeMap<String, Pin>,
    cache: &Path,
    dir: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    pins.iter().try_for_each(|(name, pin)| {
        let label = format!("{name}@{}", pin.version);
        sofi_core::package_dir(cache, name, &pin.version)
            .map_or(Ok(0), |from| copy_tree(&from, &dir.join(&label)))
            .map_err(|error| Error::Unreadable {
                path: label.clone(),
                message: error.to_string(),
            })
            .map(|copied| {
                // A closed stream only loses the notes, not the run.
                drop(writeln!(
                    out,
                    "{label}: {copied} files written to {}",
                    dir.display()
                ));
            })
    })
}

/// Runs `sofi assets`.
pub(crate) fn assets(args: &Assets, out: &mut impl Write) -> Result<(), Error> {
    let cache = cache_dir(args.cache.as_ref())?;
    if let Some(manifest) = &args.manifest {
        let lock = lock_of(manifest)?;
        vendor(&lock, &cache, &args.dir).map(|copied| {
            // A closed stream only loses the notes, not the run.
            drop(writeln!(
                out,
                "{}: {copied} files written to {}",
                lock.display(),
                args.dir.display()
            ));
        })
    } else {
        let (libraries, pins) = inputs(&args.config)?;
        libraries.iter().try_for_each(|root| {
            vendor_library(root, &args.dir).map(|copied| {
                drop(writeln!(
                    out,
                    "{}: {copied} files written to {}",
                    root.display(),
                    args.dir.display()
                ));
            })
        })?;
        vendor_pins(&pins, &cache, &args.dir, out)
    }
}
