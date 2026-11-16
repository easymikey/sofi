//! `sofi vendor`: the files the generated import map reaches, from the cache
//! and the library, into a directory a web server serves.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use sofi::{Cache, is_type_only};

use super::generate::config_jobs::of_job_entry;
use crate::error::Error as JobError;
use crate::{
    dependencies::package_json::library_name_at,
    shell::{cache_dir, lock_found, verified_dir},
};
use sofi_core::{
    config::{self as config_file, together},
    file::{Cause, Error as FileError},
    lock::{self, Locked},
    npmrc::Beside,
    package::{PackageName, ParseError, Pin, Version},
};

/// The error of `sofi vendor`.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Error {
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(#[from] FileError),
    #[error("the entries of the config file have problems")]
    Problems(#[related] Vec<JobError>),
    #[error(transparent)]
    #[diagnostic(transparent)]
    Library(#[from] JobError),
    #[error(transparent)]
    #[diagnostic(transparent)]
    Lock(#[from] lock::Error),
    #[error("cannot vendor {name} {version}")]
    Vendor {
        name: PackageName,
        version: Version,
        #[source]
        source: FileError,
    },
    /// The name of the library's package.json, which names its vendor
    /// directory, is not a package name.
    #[error("cannot vendor the library at {}", path.display())]
    VendorLibrary {
        path: PathBuf,
        #[source]
        source: ParseError,
    },
    /// The `version` of a package.json is not a version.
    #[error("{text} in {} is not a version", path.display())]
    NotAVersion { path: PathBuf, text: String },
}

/// The library directories of the path dependencies and the pins of a config
/// file.
type FetchInputs = (Vec<PathBuf>, BTreeMap<PackageName, Pin>);

/// The library at `library` when its package.json names it `name`.
fn named_library(name: &str, library: PathBuf) -> Result<PathBuf, JobError> {
    let found = library_name_at(&library)?;
    if found == name {
        Ok(library)
    } else {
        Err(JobError::NameMismatch {
            name: name.to_owned(),
            path: library.join("package.json"),
            found,
        })
    }
}

/// What `sofi vendor` reads of the config file `path` with `text`: the library
/// directories of the path dependencies, each named as its key says, and the
/// `[pins]`.
fn fetch_inputs(path: &Path, text: &str) -> Result<FetchInputs, Vec<JobError>> {
    let (libraries, pins) = config_file::fetch_entries(path, text)
        .map_err(|problems| problems.into_iter().map(JobError::from).collect::<Vec<_>>())?;
    together(libraries.into_iter().map(|(name, library)| {
        named_library(&name, library).map_err(|problem| of_job_entry(path, &name, vec![problem]))
    }))
    .map(|libraries| (libraries, pins))
}

/// The library directories of the path dependencies and the pins of the
/// config file.
fn inputs(config_path: &Path) -> Result<FetchInputs, Error> {
    let text = std::fs::read_to_string(config_path).map_err(|error| FileError::Read {
        path: config_path.to_owned(),
        cause: Cause(error.kind()),
    })?;
    fetch_inputs(config_path, &text).map_err(Error::Problems)
}

/// Extensions a browser loads from a package; sources, declarations, source
/// maps, docs and tests stay behind.
const SERVED: &[&str] = &["js", "mjs", "cjs", "json", "css", "wasm"];

/// Directories that hold no runtime file.
const SKIPPED: &[&str] = &["node_modules", "test", "tests", "docs", "__tests__"];

pub(crate) use sofi_core::app::Vendor;

/// The files under `dir` a browser may need, without following symlinks or
/// entering `vendor`, the canonical directory being written.
fn files(dir: &Path, vendor: Option<&Path>) -> Result<Vec<PathBuf>, FileError> {
    let unreadable = |error: std::io::Error| FileError::Read {
        path: dir.to_owned(),
        cause: Cause(error.kind()),
    };
    std::fs::read_dir(dir)
        .map_err(unreadable)?
        .map(|entry| entry.map_err(unreadable).and_then(|entry| entry_files(&entry, vendor)))
        .collect::<Result<Vec<_>, _>>()
        .map(|found| found.concat())
}

/// The served files of one directory `entry`: itself, or those under it.
fn entry_files(
    entry: &std::fs::DirEntry,
    vendor: Option<&Path>,
) -> Result<Vec<PathBuf>, FileError> {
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
        Ok(vec![path])
    } else {
        Ok(Vec::new())
    }
}

/// The `name@version` directory a package is vendored under.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Label {
    name: PackageName,
    version: Version,
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.name, self.version)
    }
}

/// One source directory and where it goes under the vendor directory.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Package {
    from: PathBuf,
    label: Label,
}

/// Splits `packages` into those to copy and the count of type-only ones left
/// out; `type_only` says which `from` holds no JavaScript.
fn decide(packages: Vec<Package>, type_only: impl Fn(&Path) -> bool) -> (Vec<Package>, usize) {
    let (skipped, kept): (Vec<_>, Vec<_>) =
        packages.into_iter().partition(|package| type_only(&package.from));
    (kept, skipped.len())
}

/// Copies the served files of `package.from` to its label in `dir`, leaving those
/// that are already equal; the count of files written.
fn vendor_package(package: &Package, dir: &Path) -> Result<usize, Error> {
    let to = dir.join(package.label.to_string());
    // A vendor directory inside a library would otherwise be copied into itself.
    let vendor = std::fs::canonicalize(dir).ok();
    files(&package.from, vendor.as_deref())
        .and_then(|found| copy_files(&found, &package.from, &to))
        .map_err(|source| Error::Vendor {
            name: package.label.name.clone(),
            version: package.label.version.clone(),
            source,
        })
}

/// Copies each of `found`, files of `from`, to its place under `to`; the count
/// of files written.
fn copy_files(found: &[PathBuf], from: &Path, to: &Path) -> Result<usize, FileError> {
    found.iter().try_fold(0, |count, file| copy_file(file, from, to).map(|copied| count + copied))
}

/// The directory in `cache` of `name` at `pin`, unless the cache lacks it or
/// holds another tarball than the pin's integrity names.
fn cached(cache: &Cache, name: &PackageName, pin: &Pin) -> Result<PathBuf, Error> {
    verified_dir(cache, name.as_str(), &pin.version, pin.integrity.as_str())
        .map(|from| from.path().to_path_buf())
        .ok_or_else(|| {
            FileError::Uncached { name: name.clone(), version: pin.version.clone() }.into()
        })
}

/// Copies `file` of `from` to its place under `to` unless it is equal there;
/// how many files that wrote.
fn copy_file(file: &Path, from: &Path, to: &Path) -> Result<usize, FileError> {
    let target = file.strip_prefix(from).map_or_else(|_| to.to_path_buf(), |rel| to.join(rel));
    let source = std::fs::read(file)
        .map_err(|error| FileError::Read { path: file.to_owned(), cause: Cause(error.kind()) })?;
    if std::fs::read(&target).is_ok_and(|current| current == source) {
        return Ok(0);
    }
    target
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(file, &target))
        .map(|_| 1)
        .map_err(move |error| FileError::Write { path: target, cause: Cause(error.kind()) })
}

/// The library in `root` as a `Package` from its package.json; `None` when it
/// has none, an error when its name or version is not one, because the label
/// becomes a path under the vendor directory.
fn library(root: &Path) -> Result<Option<Package>, Error> {
    let path = root.join("package.json");
    let value: Option<serde_json::Value> =
        std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok());
    let field = |key| value.as_ref().and_then(|value| value.get(key)?.as_str());
    let (Some(name), Some(version)) = (field("name"), field("version")) else {
        return Ok(None);
    };
    let name = PackageName::try_from(name)
        .map_err(|source| Error::VendorLibrary { path: root.to_owned(), source })?;
    // The semver error says only that it failed, which the head already says.
    let version = Version::parse(version)
        .map_err(|_| Error::NotAVersion { path: path.clone(), text: version.to_owned() })?;
    Ok(Some(Package { from: root.to_path_buf(), label: Label { name, version } }))
}

/// The cached directory of each pin, as a `Package`.
fn pinned(pins: &BTreeMap<PackageName, Pin>, cache: &Cache) -> Result<Vec<Package>, Error> {
    pins.iter()
        .map(|(name, pin)| {
            cached(cache, name, pin).map(|from| Package {
                from,
                label: Label { name: name.clone(), version: pin.version.clone() },
            })
        })
        .collect()
}

/// Vendors the packages of one lock and its library into `dir`; the count of
/// files written and of type-only packages left out.
fn copy_package_files(manifest: &Path, cache: &Cache, dir: &Path) -> Result<(usize, usize), Error> {
    let locked = Locked::lock(manifest, lock_found(manifest)?)?;
    let packages = locked
        .entries()
        .iter()
        .filter_map(|(name, version, check)| {
            // A lock entry always carries its digest.
            let integrity = check.digest()?.clone();
            let pin = Pin { version: version.clone(), integrity };
            Some(cached(cache, name, &pin).map(|from| Package {
                from,
                label: Label { name: name.clone(), version: pin.version },
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let own = library(&locked.dir())?;
    let (kept, skipped) = decide(packages, is_type_only);
    kept.iter()
        .chain(&own)
        .try_fold(0, |count, source| vendor_package(source, dir).map(|copied| count + copied))
        .map(|copied| (copied, skipped))
}

/// Copies the pinned packages into `dir`, one line each, except the type-only
/// ones; how many of those it left out.
fn vendor_pins(
    pins: &BTreeMap<PackageName, Pin>,
    cache: &Cache,
    dir: &Path,
    out: &mut impl Write,
) -> Result<usize, Error> {
    let (kept, skipped) = decide(pinned(pins, cache)?, is_type_only);
    kept.iter().try_for_each(|source| {
        vendor_package(source, dir).map(|copied| note_written(out, &source.label, copied, dir))
    })?;
    Ok(skipped)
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
    copy_package_files(manifest, cache, dir).map(|(copied, skipped)| {
        note_written(out, manifest.display(), copied, dir);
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
        library(root)?
            .map_or(Ok(0), |own| vendor_package(&own, dir))
            .map(|copied| note_written(out, root.display(), copied, dir))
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

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::render::words;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn source(from: &str, name: &str) -> Result<Package, Box<dyn std::error::Error>> {
        Ok(Package {
            from: PathBuf::from(from),
            label: Label { name: PackageName::try_from(name)?, version: Version::parse("1.0.0")? },
        })
    }

    #[test]
    fn decide_leaves_out_type_only_sources_and_counts_them() -> TestResult {
        let packages = vec![source("/a", "a")?, source("/types", "t")?];

        let (kept, skipped) = decide(packages, |from| from == Path::new("/types"));

        assert_eq!(kept, vec![source("/a", "a")?]);
        assert_eq!(skipped, 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn vendoring_fails_on_a_directory_it_cannot_read() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let from = root.path().join("lib");
        let hidden = from.join("hidden");
        std::fs::create_dir_all(&hidden)?;
        std::fs::write(from.join("a.js"), "a")?;
        std::fs::write(hidden.join("b.js"), "b")?;
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000))?;

        let copied = vendor_package(
            &Package { from, label: source("/a", "a")?.label },
            &root.path().join("out"),
        );

        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755))?;
        assert_eq!(
            copied.err().map(|error| words(&error)),
            Some(vec![
                "cannot vendor a 1.0.0".to_owned(),
                format!("cannot read {}", hidden.display()),
                "permission denied".to_owned(),
            ])
        );
        Ok(())
    }

    /// The lines of the error of vendoring the library at `root` whose
    /// package.json is `json`.
    fn library_error(root: &Path, json: &str) -> Result<Option<Vec<String>>, std::io::Error> {
        std::fs::write(root.join("package.json"), json)?;
        Ok(library(root).err().map(|error| words(&error)))
    }

    #[test]
    fn a_library_whose_name_is_not_one_is_not_vendored() -> TestResult {
        let root = tempfile::tempdir()?;
        assert_eq!(
            library_error(root.path(), r#"{"name": "a/b/c", "version": "1.0.0"}"#)?,
            Some(vec![
                format!("cannot vendor the library at {}", root.path().display()),
                "a/b/c is not a package name".to_owned(),
            ])
        );
        Ok(())
    }

    #[test]
    fn a_library_whose_version_is_not_one_is_not_vendored() -> TestResult {
        let root = tempfile::tempdir()?;
        let json = root.path().join("package.json");
        assert_eq!(
            library_error(root.path(), r#"{"name": "a", "version": "one"}"#)?,
            Some(vec![format!("one in {} is not a version", json.display())])
        );
        Ok(())
    }

    #[test]
    fn a_missing_config_file_gives_the_io_kind() -> TestResult {
        let root = tempfile::tempdir()?;
        let config = root.path().join("sofi.toml");
        assert_eq!(
            inputs(&config).err().map(|error| words(&error)),
            Some(vec![format!("cannot read {}", config.display()), "entity not found".to_owned(),])
        );
        Ok(())
    }

    #[test]
    fn a_lock_that_is_not_json_names_the_lock_then_the_fault() -> TestResult {
        let root = tempfile::tempdir()?;
        let lock = root.path().join("package-lock.json");
        std::fs::write(&lock, "x")?;
        let cache = Cache::new(root.path().join("cache"));
        assert_eq!(
            copy_package_files(&root.path().join("package.json"), &cache, &root.path().join("out"))
                .err()
                .map(|error| words(&error)),
            Some(vec![
                format!("cannot read the lock {}", lock.display()),
                "expected value at line 1 column 1".to_owned(),
            ])
        );
        Ok(())
    }

    #[rstest]
    #[case::no_cache(
        Error::Library(JobError::NoCache),
        &["there is no cache directory", "help: set XDG_CACHE_HOME or HOME"]
    )]
    fn a_command_error_renders_its_help_apart(#[case] error: Error, #[case] lines: &[&str]) {
        assert_eq!(words(&error), lines);
    }

    #[test]
    fn each_problem_is_a_related_report() {
        let error = Error::Problems(vec![
            JobError::Config(config_file::Error::NoSource),
            JobError::NoManifests,
        ]);
        assert_eq!(miette::Diagnostic::related(&error).map(Iterator::count), Some(2));
    }

    #[test]
    fn a_label_displays_as_name_at_version() -> TestResult {
        assert_eq!(source("/a", "@acme/ui")?.label.to_string(), "@acme/ui@1.0.0");
        Ok(())
    }
}
