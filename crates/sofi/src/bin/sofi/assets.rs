//! `sofi assets`: the files the generated import map reaches, from the cache
//! and the library, into a directory a web server serves.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use crate::fetch::{Error, cache_dir, lock_of, locked, manifests};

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
    /// nearest one above it. Default: the manifests of the config file.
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

/// The library's `name@version` from the package.json next to its lock.
fn library(lock: &Path) -> Option<(PathBuf, String)> {
    let root = lock.parent()?;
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
    let own = library(lock).map(|(root, name)| (root, dir.join(name)));
    packages
        .chain(own)
        .try_fold(0, |count, (from, to)| {
            copy_tree(&from, &to).map(|copied| count + copied)
        })
        .map_err(|error| failed(error.to_string()))
}

/// Runs `sofi assets`.
pub(crate) fn assets(args: &Assets, out: &mut impl Write) -> Result<(), Error> {
    let cache = cache_dir(args.cache.as_ref())?;
    manifests(args.manifest.as_ref(), &args.config)?
        .iter()
        .map(|manifest| lock_of(manifest))
        .collect::<Result<std::collections::BTreeSet<_>, _>>()?
        .iter()
        .try_for_each(|lock| {
            vendor(lock, &cache, &args.dir).map(|copied| {
                // A closed stream only loses the notes, not the run.
                drop(writeln!(
                    out,
                    "{}: {copied} files written to {}",
                    lock.display(),
                    args.dir.display()
                ));
            })
        })
}
