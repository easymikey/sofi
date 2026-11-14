//! The config file `sofi.toml` as written: its `[dependencies]` and `[pins]`,
//! read into [`Job`]s for `sofi gen` and into what `sofi fetch` needs, and
//! edited as a [`ConfigDoc`] by the commands that write it.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use nodejs_semver::Range;
use sofi_core::Cache;
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use super::{
    add::default_output,
    program::Error,
    types::{Integrity, PackageName, Version},
};
use crate::commands::generate::job::{BackendChoice, Entry, Job, Layout, RenameRule};

pub(crate) const DEPENDENCIES: &str = "dependencies";
pub(crate) const PINS: &str = "pins";
pub(crate) const VERSION: &str = "version";
pub(crate) const PATH: &str = "path";
pub(crate) const OUTPUT: &str = "output";
pub(crate) const BACKEND: &str = "backend";
pub(crate) const INTEGRITY: &str = "integrity";

/// One `[pins]` entry of the config file: the exact version of a package of
/// the resolved tree and the digest its tarball must have.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    /// The exact version.
    #[serde(deserialize_with = "version")]
    pub(crate) version: Version,
    /// The `sha512-<base64>` of the tarball.
    pub(crate) integrity: Integrity,
}

/// A version as written, parsed; `Version`'s own serde is behind a feature.
fn version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
    let text: String = serde::Deserialize::deserialize(deserializer)?;
    Version::parse(&text).map_err(serde::de::Error::custom)
}

/// One `[dependencies]` entry of the config file as written.
#[derive(Debug)]
enum Dependency {
    /// A library with a Custom Elements Manifest, whose code `sofi gen` writes
    /// to its `output`.
    Library(Library),
    /// A package without one (htmx, Alpine): pinned and vendored, no code.
    Script,
}

impl Dependency {
    /// The library, unless it is a script.
    fn into_library(self) -> Option<Library> {
        match self {
            Self::Library(library) => Some(library),
            Self::Script => None,
        }
    }
}

/// A [`Dependency`] that has an `output`.
#[derive(Debug)]
struct Library {
    /// The library directory of a path dependency.
    path: Option<PathBuf>,
    /// The npm range of a registry dependency.
    version: Option<String>,
    /// A `.rs` file, or a directory.
    output: PathBuf,
    types: Option<PathBuf>,
    backend: BackendChoice,
    layout: Layout,
    only: Vec<String>,
    except: Vec<String>,
    rename: Vec<RenameRule>,
}

/// The keys of an entry written as a table, all optional.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawDependency {
    path: Option<PathBuf>,
    version: Option<String>,
    output: Option<PathBuf>,
    types: Option<PathBuf>,
    backend: Option<BackendChoice>,
    layout: Option<Layout>,
    only: Vec<String>,
    except: Vec<String>,
    rename: Vec<RenameRule>,
}

impl RawDependency {
    /// Whether it has a `version` and nothing that asks for code.
    fn is_script(&self) -> bool {
        self.path.is_none()
            && self.version.is_some()
            && self.types.is_none()
            && self.backend.is_none()
            && self.layout.is_none()
            && self.only.is_empty()
            && self.except.is_empty()
            && self.rename.is_empty()
    }
}

impl TryFrom<RawDependency> for Dependency {
    type Error = &'static str;

    fn try_from(raw: RawDependency) -> Result<Self, Self::Error> {
        let script = raw.is_script();
        match raw.output {
            Some(output) => Ok(Self::Library(Library {
                path: raw.path,
                version: raw.version,
                output,
                types: raw.types,
                backend: raw.backend.unwrap_or_default(),
                layout: raw.layout.unwrap_or_default(),
                only: raw.only,
                except: raw.except,
                rename: raw.rename,
            })),
            None if script => Ok(Self::Script),
            None => Err(
                "has no output: set `output` to generate code, or keep only `version` to pin a script",
            ),
        }
    }
}

/// Reads an entry written as a range or as a table.
struct Reader;

impl<'de> serde::de::Visitor<'de> for Reader {
    type Value = RawDependency;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an npm range or a table")
    }

    fn visit_str<E>(self, v: &str) -> Result<RawDependency, E> {
        Ok(RawDependency { version: Some(v.to_owned()), ..RawDependency::default() })
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<RawDependency, A::Error> {
        serde::Deserialize::deserialize(serde::de::value::MapAccessDeserializer::new(map))
    }
}

impl<'de> serde::Deserialize<'de> for Dependency {
    /// A string is the range of a script dependency; a table has the keys of
    /// [`RawDependency`].
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(Reader)
            .and_then(|raw| Self::try_from(raw).map_err(serde::de::Error::custom))
    }
}

/// The `[pins]` of a config file and the cache their packages are in, when known.
#[derive(Clone, Copy)]
struct Pinned<'a> {
    pins: &'a BTreeMap<PackageName, Pin>,
    cache: Option<&'a Cache>,
}

/// The entry of the dependency `name`, its paths relative to `dir`: the
/// manifest is the `customElements` of the library's package.json. A
/// registry dependency's library is the package its pin names in the cache;
/// the dependencies of a path dependency's library must be pinned, and
/// cached when the cache is known.
fn entry(
    dependency: Library,
    name: &str,
    dir: &Path,
    pinned: Pinned<'_>,
) -> Result<Entry, Problem> {
    let Pinned { pins, cache } = pinned;
    let (library, is_path) = match (dependency.path, dependency.version) {
        (Some(path), None) => Ok((dir.join(path), true)),
        (None, Some(range)) => {
            pinned_library(name, &range, pins, cache).map(|library| (library, false))
        }
        (None, None) => Err(Problem::NoSource),
        (Some(_), Some(_)) => Err(Problem::TwoSources),
    }?;
    let (package_json, text) = read_package_json(&library)?;
    let found = super::package_field(Some(&text), &["name"]);
    if found.as_deref() != Some(name) {
        return Err(Problem::NameMismatch {
            name: name.to_owned(),
            path: package_json,
            found: found.unwrap_or_default(),
        });
    }
    let manifest = super::package_field(Some(&text), &["customElements"])
        .and_then(|field| sofi_core::package_file(&library, &field))
        .ok_or_else(|| Problem::NoCustomElements { path: package_json.clone() })?;
    if is_path {
        pinned_dependencies(&package_json, &text, pins, cache)?;
    }
    Ok(Entry {
        manifests: vec![manifest],
        output: dir.join(dependency.output),
        types: dependency.types.map(|types| dir.join(types)),
        backend: dependency.backend,
        layout: dependency.layout,
        only: dependency.only,
        except: dependency.except,
        rename: dependency.rename,
        pins: Some(
            pins.iter()
                .map(|(package, pin)| sofi_core::Pin {
                    name: package.to_string(),
                    version: pin.version.to_string(),
                    integrity: pin.integrity.as_str().to_owned(),
                })
                .collect(),
        ),
    })
}

/// The path and the text of the package.json of the library `library`.
fn read_package_json(library: &Path) -> Result<(PathBuf, String), Problem> {
    let path = library.join("package.json");
    std::fs::read_to_string(&path)
        .map(|text| (path.clone(), text))
        .map_err(|error| Problem::PackageJson { path, message: error.to_string() })
}

/// The `name` of the library in the directory `library`, which must have one
/// and a `customElements` field.
pub(crate) fn library_name_at(library: &Path) -> Result<String, Problem> {
    let (path, text) = read_package_json(library)?;
    library_name(&path, &text)
}

/// The `name` in the `text` of a library's package.json at `package_json`,
/// which must have one and a `customElements` field.
pub(crate) fn library_name(package_json: &Path, text: &str) -> Result<String, Problem> {
    let path = package_json.to_path_buf();
    super::package_field(Some(text), &["customElements"])
        .ok_or_else(|| Problem::NoCustomElements { path: path.clone() })?;
    super::package_field(Some(text), &["name"]).ok_or(Problem::NoName { path })
}

/// The (name, range) of the packages the package.json `text` at `package_json`
/// needs at run time: its `dependencies` and `peerDependencies`; text that is
/// not JSON is an error, not no dependencies.
pub(crate) fn library_dependencies(
    package_json: &Path,
    text: &str,
) -> Result<Vec<(String, String)>, Problem> {
    let package: serde_json::Value = serde_json::from_str(text).map_err(|error| {
        Problem::PackageJson { path: package_json.to_path_buf(), message: error.to_string() }
    })?;
    Ok(["dependencies", "peerDependencies"]
        .iter()
        .filter_map(|field| package.get(field)?.as_object())
        .flatten()
        .filter_map(|(name, range)| Some((name.clone(), range.as_str()?.to_owned())))
        .collect())
}

/// Whether every runtime dependency of the library whose package.json is
/// `text` at `package_json` is in `pins` and, when `cache` is known, fetched.
fn pinned_dependencies(
    package_json: &Path,
    text: &str,
    pins: &BTreeMap<PackageName, Pin>,
    cache: Option<&Cache>,
) -> Result<(), Problem> {
    library_dependencies(package_json, text)?.iter().try_for_each(|(name, _)| {
        let pin =
            pins.get(name.as_str()).ok_or_else(|| Problem::NotPinned { name: name.clone() })?;
        cache.map_or(Ok(()), |cache| cached(cache, name, pin))
    })
}

/// Whether the package `name` at `pin` is fetched into `cache`, with the
/// pin's integrity.
fn cached(cache: &Cache, name: &str, pin: &Pin) -> Result<(), Problem> {
    let version = pin.version.to_string();
    cache
        .package(name, &version)
        .filter(|package| package.verified(pin.integrity.as_str()))
        .map(drop)
        .ok_or_else(|| Problem::NotCached { name: name.to_owned(), version })
}

/// The directory in `cache` of the package `name` as `pins` hold it, which
/// must satisfy `range` and be fetched with the pin's integrity.
fn pinned_library(
    name: &str,
    range: &str,
    pins: &BTreeMap<PackageName, Pin>,
    cache: Option<&Cache>,
) -> Result<PathBuf, Problem> {
    let pin = pins.get(name).ok_or_else(|| Problem::NotPinned { name: name.to_owned() })?;
    let wanted = Range::parse(range).map_err(|error| Problem::BadRange {
        range: range.to_owned(),
        message: error.to_string(),
    })?;
    let version = pin.version.to_string();
    Some(&pin.version).filter(|pinned| pinned.satisfies(&wanted)).ok_or_else(|| {
        Problem::PinOutsideRange { version: version.clone(), range: range.to_owned() }
    })?;
    cache
        .ok_or(Problem::NoCache)?
        .package(name, &version)
        .filter(|library| {
            library.path().join("package.json").is_file()
                && library.verified(pin.integrity.as_str())
        })
        .map(|library| library.path().to_path_buf())
        .ok_or_else(|| Problem::NotCached { name: name.to_owned(), version })
}

/// Something wrong with a [`Job`] or the config file.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Problem {
    /// The config file cannot be read or parsed.
    #[error("{}: {message}", path.display())]
    Config {
        /// The config file.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
    /// The config file has no `[dependencies]` table.
    #[error("{} has no [dependencies]: run `sofi add <package>` to add a library", path.display())]
    NoDependencies {
        /// The config file.
        path: PathBuf,
    },
    /// An entry lists no manifest.
    #[error("manifests is empty")]
    NoManifests,
    /// A `.rs` output takes one manifest.
    #[error("output {} is a file but {count} manifests were given", output.display())]
    FileForMany {
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module directory takes one manifest.
    #[error("layout {layout} writes one directory, not {count} manifests to {}", output.display())]
    LayoutForMany {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module layout needs a directory, not a `.rs` file.
    #[error("layout {layout} writes a directory, not {}", output.display())]
    LayoutForFile {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
    },
    /// The output has no last component to name the module directory.
    #[error("{} has no directory name", output.display())]
    NoDirName {
        /// The output.
        output: PathBuf,
    },
    /// A manifest whose file stem would name its file in a directory output
    /// is not UTF-8.
    #[error("{} has a file name that is not UTF-8: rename it", manifest.display())]
    NotUtf8Stem {
        /// The manifest.
        manifest: PathBuf,
    },
    /// Printing the features table needs the `features` layout.
    #[error("print-features needs layout features, not {layout}")]
    PrintFeatures {
        /// The layout.
        layout: &'static str,
    },
    /// Two entries of the config file write the same path, or one writes
    /// inside the other's module directory.
    #[error(
        "{} [dependencies] {first:?} and {second:?} both write {}; give each its own output",
        config.display(),
        output.display()
    )]
    Overlap {
        /// The config file.
        config: PathBuf,
        /// The earlier entry.
        first: String,
        /// The later entry.
        second: String,
        /// The path both write.
        output: PathBuf,
    },
    /// A generation flag given without manifests, where the config file's
    /// entries decide instead.
    #[error("{flag} needs manifests; without them set it per entry in {}", config.display())]
    FlagWithConfig {
        /// The flag as typed in its long form.
        flag: &'static str,
        /// The config file.
        config: PathBuf,
    },
    /// A registry dependency, or a dependency of a path library, has no entry
    /// in `[pins]`.
    #[error("{name} has no pin in [pins]; run `sofi add` or `sofi update` to write it")]
    NotPinned {
        /// The package.
        name: String,
    },
    /// The `version` of a registry dependency is not an npm range.
    #[error("cannot read the range {range}: {message}")]
    BadRange {
        /// The range as written.
        range: String,
        /// What is wrong with it.
        message: String,
    },
    /// The pinned version is not in the dependency's range.
    #[error("the pin {version} does not satisfy {range}; run `sofi update`")]
    PinOutsideRange {
        /// The pinned version.
        version: String,
        /// The range of the dependency.
        range: String,
    },
    /// A registry dependency needs the cache, which has no place to be.
    #[error("no cache directory: set XDG_CACHE_HOME or HOME")]
    NoCache,
    /// The pinned package is not in the cache.
    #[error("{name}@{version} is not in the cache; run `sofi fetch`")]
    NotCached {
        /// The package.
        name: String,
        /// The pinned version.
        version: String,
    },
    /// A dependency has neither `path` nor `version`.
    #[error(
        "has neither path nor version: set `path` to a library folder or `version` to an npm range"
    )]
    NoSource,
    /// A dependency has both `path` and `version`.
    #[error(
        "has both path and version: keep `path` for a library folder or `version` for an npm package"
    )]
    TwoSources,
    /// The library's package.json cannot be read.
    #[error("{}: {message}", path.display())]
    PackageJson {
        /// The package.json.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
    /// The package.json has no `name`.
    #[error("{} has no name field", path.display())]
    NoName {
        /// The package.json.
        path: PathBuf,
    },
    /// The dependency key is not the package.json `name`.
    #[error("{} names {found:?}, not {name:?}", path.display())]
    NameMismatch {
        /// The dependency key.
        name: String,
        /// The package.json.
        path: PathBuf,
        /// Its `name`, empty when it has none.
        found: String,
    },
    /// The package.json has no `customElements` field inside the package.
    #[error("{} has no customElements field inside the package", path.display())]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// A problem of one `[dependencies]` entry of the config file.
    #[error("{} [dependencies] {name:?}: {problem}", path.display())]
    Entry {
        /// The config file.
        path: PathBuf,
        /// The dependency key.
        name: String,
        /// What is wrong with it.
        problem: Box<Problem>,
    },
}

/// The config file as written.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    // Absent is told apart from empty by `read_file`, for a clearer error.
    #[serde(default)]
    dependencies: BTreeMap<String, Dependency>,
    #[serde(default)]
    pins: BTreeMap<PackageName, Pin>,
}

/// The config file `path` with `text`, and the directory its paths are
/// relative to.
fn read_file(path: &Path, text: &str) -> Result<(PathBuf, File), Vec<Problem>> {
    let has_dependencies =
        text.parse::<toml::Table>().is_ok_and(|table| table.contains_key("dependencies"));
    toml::from_str(text)
        .map_err(|error: toml::de::Error| {
            vec![Problem::Config { path: path.to_path_buf(), message: toml_message(text, &error) }]
        })
        .and_then(|file| {
            has_dependencies
                .then(|| (path.parent().map_or_else(PathBuf::new, Path::to_path_buf), file))
                .ok_or_else(|| vec![Problem::NoDependencies { path: path.to_path_buf() }])
        })
}

/// The message of the TOML `error` with the line of `text` it points at.
fn toml_message(text: &str, error: &toml::de::Error) -> String {
    let line = error
        .span()
        .and_then(|span| text.get(..span.start))
        .map_or_else(String::new, |before| format!("line {}: ", before.matches('\n').count() + 1));
    format!("{line}{}", error.message())
}

/// `problems` of the dependency `name` of the config file `path`.
fn of_entry(path: &Path, name: &str, problems: Vec<Problem>) -> Vec<Problem> {
    problems
        .into_iter()
        .map(|problem| Problem::Entry {
            path: path.to_path_buf(),
            name: name.to_owned(),
            problem: Box::new(problem),
        })
        .collect()
}

/// The values of `results`, or every problem of the failed ones.
fn together<T>(
    results: impl Iterator<Item = Result<T, Vec<Problem>>>,
) -> Result<Vec<T>, Vec<Problem>> {
    let (found, failed): (Vec<_>, Vec<_>) = results.partition(Result::is_ok);
    let problems: Vec<Problem> = failed.into_iter().filter_map(Result::err).flatten().collect();
    if problems.is_empty() {
        Ok(found.into_iter().filter_map(Result::ok).collect())
    } else {
        Err(problems)
    }
}

/// The `[dependencies]` of the config file `path` with `text`, as jobs whose
/// paths are relative to the file's directory, or every problem. A registry
/// dependency reads its pinned package from `cache`.
///
/// Two entries whose outputs overlap are a problem; with `print_features`,
/// so is an entry without the `features` layout.
pub(crate) fn parse_config(
    path: &Path,
    text: &str,
    print_features: bool,
    cache: Option<&Cache>,
) -> Result<Vec<Job>, Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    let libraries = file
        .dependencies
        .into_iter()
        .filter_map(|(name, dependency)| dependency.into_library().map(|library| (name, library)));
    let named = together(libraries.map(|(name, dependency)| {
        let layout = dependency.layout;
        let misfit = (print_features && layout != Layout::Features)
            .then(|| Problem::PrintFeatures { layout: layout.name() });
        let pinned = Pinned { pins: &file.pins, cache };
        let job = entry(dependency, &name, &dir, pinned)
            .map_err(|problem| vec![problem])
            .and_then(Job::try_from);
        fitting(job, misfit)
            .map_err(|problems| of_entry(path, &name, problems))
            .map(|job| (name, job))
    }))?;
    let overlaps = crate::commands::generate::overlaps(path, &named);
    if overlaps.is_empty() {
        Ok(named.into_iter().map(|(_, job)| job).collect())
    } else {
        Err(overlaps)
    }
}

/// `job` unless it or the entry around it has problems; then all of them.
fn fitting(job: Result<Job, Vec<Problem>>, misfit: Option<Problem>) -> Result<Job, Vec<Problem>> {
    match (job, misfit) {
        (Ok(job), None) => Ok(job),
        (job, misfit) => Err(misfit.into_iter().chain(job.err().into_iter().flatten()).collect()),
    }
}

/// The library at `library` when its package.json names it `name`.
fn named_library(name: &str, library: PathBuf) -> Result<PathBuf, Problem> {
    let found = library_name_at(&library)?;
    if found == name {
        Ok(library)
    } else {
        Err(Problem::NameMismatch {
            name: name.to_owned(),
            path: library.join("package.json"),
            found,
        })
    }
}

/// The library directories of the path dependencies and the pins of a config
/// file.
pub(crate) type FetchInputs = (Vec<PathBuf>, BTreeMap<PackageName, Pin>);

/// What `sofi fetch` reads of the config file `path` with `text`: the library
/// directories of the path dependencies, each named as its key says, and the
/// `[pins]`.
pub(crate) fn fetch_inputs(path: &Path, text: &str) -> Result<FetchInputs, Vec<Problem>> {
    let (libraries, pins) = fetch_entries(path, text)?;
    together(libraries.into_iter().map(|(name, library)| {
        named_library(&name, library).map_err(|problem| of_entry(path, &name, vec![problem]))
    }))
    .map(|libraries| (libraries, pins))
}

/// The path dependencies of the config file `path` with `text`, as their key
/// and library directory, and the `[pins]`; nothing is read.
pub(crate) fn fetch_entries(path: &Path, text: &str) -> Result<FetchEntries, Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    let libraries = file
        .dependencies
        .into_iter()
        .filter_map(|(name, dependency)| {
            let library = dependency.into_library()?.path?;
            Some((name, dir.join(library)))
        })
        .collect();
    Ok((libraries, file.pins))
}

/// The path dependencies, by key and library directory, and the pins of a
/// config file.
pub(crate) type FetchEntries = (Vec<(String, PathBuf)>, BTreeMap<PackageName, Pin>);

/// Where a `[dependencies]` entry takes its library from, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// A registry range; parsed by whoever asks for it, so its error can
    /// name who asked.
    Range(String),
    /// A library directory, relative to the config file.
    Path(String),
    /// Read: an entry without either. Written: the entry's source is kept.
    Neither,
}

/// What an entry to write is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Code is generated: the `backend` and `output` when given; a new entry
    /// gets the default output.
    Library { backend: Option<BackendChoice>, output: Option<String> },
    /// A script to vendor: written as a bare range, without `output`.
    Script,
}

/// One `[dependencies]` entry to write: its source and what it is for.
#[derive(Debug, Clone)]
pub(crate) struct Edit {
    pub(crate) name: String,
    pub(crate) source: Source,
    pub(crate) kind: Kind,
}

/// The config file as written, comments and layout kept, for the commands
/// that edit it; it reads the same keys as [`File`].
#[derive(Debug, Clone)]
pub(crate) struct ConfigDoc(DocumentMut, BTreeMap<PackageName, Pin>);

/// The `[pins]` of a config file alone.
#[derive(serde::Deserialize)]
struct PinsOnly {
    #[serde(default)]
    pins: BTreeMap<PackageName, Pin>,
}

impl ConfigDoc {
    /// The config file `path` with `text`; an empty text is an empty file. A
    /// pin that does not parse is an error, so no edit drops it silently.
    pub(crate) fn parse(path: &Path, text: &str) -> Result<Self, Error> {
        let doc: DocumentMut =
            text.parse().map_err(|error: toml_edit::TomlError| Error::config(path, &error))?;
        let PinsOnly { pins } = toml::from_str(text)
            .map_err(|error: toml::de::Error| Error::config(path, &toml_message(text, &error)))?;
        Ok(Self(doc, pins))
    }

    /// The `[dependencies]` entries, by name, each with its source.
    pub(crate) fn dependencies(&self) -> Vec<(String, Source)> {
        self.entries(DEPENDENCIES).map(|(name, item)| (name.to_owned(), source_of(item))).collect()
    }

    /// The `[pins]` entries.
    pub(crate) fn pins(&self) -> BTreeMap<PackageName, Pin> {
        self.1.clone()
    }

    /// The `output` of the entry `name`.
    pub(crate) fn output_of(&self, name: &str) -> Option<String> {
        let entry = self.0.get(DEPENDENCIES)?.as_table_like()?.get(name)?.as_table_like()?;
        Some(entry.get(OUTPUT)?.as_str()?.to_owned())
    }

    /// The doc with the entry `edit` describes, created when missing.
    pub(crate) fn with_dependency(mut self, edit: &Edit) -> Result<Self, Error> {
        let entries = self
            .0
            .entry(DEPENDENCIES)
            .or_insert(toml_edit::table())
            .as_table_like_mut()
            .ok_or(Error::NotATable(DEPENDENCIES))?;
        edit_entries(entries, edit)?;
        Ok(self)
    }

    /// The doc without the entry `name`.
    pub(crate) fn without_dependency(mut self, name: &str) -> Result<Self, Error> {
        let entries = self
            .0
            .get_mut(DEPENDENCIES)
            .and_then(Item::as_table_like_mut)
            .ok_or(Error::NotATable(DEPENDENCIES))?;
        drop(entries.remove(name));
        Ok(self)
    }

    /// The doc with its `[pins]` replaced by `pins`; no pins add no table.
    pub(crate) fn with_pins(mut self, pins: &BTreeMap<PackageName, Pin>) -> Self {
        let table: Table = pins.iter().map(|(name, pin)| (name.as_str(), pin_item(pin))).collect();
        let untouched = pins.is_empty() && self.0.get(PINS).is_none();
        drop((!untouched).then(|| self.0.insert(PINS, Item::Table(table))));
        self.1 = pins.clone();
        self
    }

    pub(crate) fn text(&self) -> String {
        self.0.to_string()
    }

    /// The `(key, item)` pairs of the table `key`, none when it is missing.
    fn entries(&self, key: &'static str) -> impl Iterator<Item = (&str, &Item)> {
        self.0.get(key).and_then(Item::as_table_like).into_iter().flat_map(TableLike::iter)
    }
}

/// Writes `edit` into the `[dependencies]` table `entries`.
fn edit_entries(entries: &mut dyn TableLike, edit: &Edit) -> Result<(), Error> {
    let fresh = !entries.contains_key(&edit.name);
    let plain = entries.get(&edit.name).and_then(Item::as_str).map(str::to_owned);
    if let Some(range) = bare_range(edit, fresh, plain.as_deref()) {
        drop(entries.insert(&edit.name, value(range)));
        return Ok(());
    }
    // A bare range has no output yet, as a new entry has none.
    let fresh = fresh || plain.is_some();
    if let Some(range) = plain {
        let table: InlineTable = [(VERSION, range)].into_iter().collect();
        drop(entries.insert(&edit.name, Item::Value(Value::InlineTable(table))));
    }
    let entry = entries
        .entry(&edit.name)
        .or_insert(Item::Value(Value::InlineTable(InlineTable::new())))
        .as_table_like_mut()
        .ok_or(Error::NotATable(DEPENDENCIES))?;
    edited(entry, edit, fresh);
    Ok(())
}

/// The bare range `edit` writes when it is a script whose entry is `fresh` or
/// already bare as `plain`.
fn bare_range(edit: &Edit, fresh: bool, plain: Option<&str>) -> Option<String> {
    match (&edit.kind, &edit.source) {
        (Kind::Library { .. }, _) => None,
        (Kind::Script, Source::Range(range)) if fresh || plain.is_some() => Some(range.clone()),
        (Kind::Script, Source::Range(_) | Source::Path(_) | Source::Neither) => {
            plain.map(str::to_owned)
        }
    }
}

/// Where the `[dependencies]` entry `item` takes its library from.
fn source_of(item: &Item) -> Source {
    if let Some(range) = item.as_str() {
        return Source::Range(range.to_owned());
    }
    let text = |key| Some(item.as_table_like()?.get(key)?.as_str()?.to_owned());
    match (text(VERSION), text(PATH)) {
        (Some(range), _) => Source::Range(range),
        (None, Some(path)) => Source::Path(path),
        (None, None) => Source::Neither,
    }
}

/// `pin` as an inline table.
fn pin_item(pin: &Pin) -> Item {
    let fields =
        [(VERSION, pin.version.to_string()), (INTEGRITY, pin.integrity.as_str().to_owned())];
    Item::Value(Value::InlineTable(fields.into_iter().collect()))
}

/// Writes `edit` into its `entry`; a `fresh` one also gets the default output.
fn edited(entry: &mut dyn TableLike, edit: &Edit, fresh: bool) {
    match &edit.source {
        Source::Range(range) => set(entry, VERSION, range),
        Source::Path(path) => {
            // An entry has one source.
            drop(entry.remove(VERSION));
            set(entry, PATH, path);
        }
        Source::Neither => {}
    }
    let Kind::Library { backend, output } = &edit.kind else { return };
    if let Some(backend) = backend {
        set(entry, BACKEND, backend.name());
    }
    if let Some(output) = output.clone().or_else(|| fresh.then(|| default_output(&edit.name))) {
        set(entry, OUTPUT, &output);
    }
}

fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    drop(table.insert(key, value(text)));
}

#[cfg(test)]
mod tests {
    use std::{error::Error, fmt::Debug};

    use super::*;

    type Outcome = Result<(), Box<dyn Error>>;

    /// The pin of `version` with `integrity`.
    fn pin(version: &str, integrity: &str) -> Result<Pin, Box<dyn Error>> {
        Ok(Pin { version: Version::parse(version)?, integrity: Integrity::parse(integrity)? })
    }

    /// `@acme/ui-kit@^1.1.0` added with maud to a doc with one path entry,
    /// and lit pinned.
    fn edited() -> Result<(ConfigDoc, BTreeMap<PackageName, Pin>), Box<dyn Error>> {
        let doc = ConfigDoc::parse(
            Path::new("sofi.toml"),
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n",
        )?;
        let edit = Edit {
            name: "@acme/ui-kit".to_owned(),
            source: Source::Range("^1.1.0".to_owned()),
            kind: Kind::Library { backend: Some(BackendChoice::Maud), output: None },
        };
        let pins = BTreeMap::from([(PackageName::parse("lit")?, pin("3.3.1", "sha512-x")?)]);
        Ok((doc.with_dependency(&edit)?.with_pins(&pins), pins))
    }

    #[test]
    fn a_new_entry_and_the_pins_are_written_as_inline_tables() -> Outcome {
        assert_eq!(
            edited()?.0.text(),
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n\"@acme/ui-kit\" = { version = \"^1.1.0\", backend = \"maud\", output = \"src/ui_kit.rs\" }\n\n[pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-x\" }\n"
        );
        Ok(())
    }

    #[test]
    fn what_the_doc_writes_the_reader_reads_back() -> Outcome {
        let (doc, pins) = edited()?;
        let file: File = toml::from_str(&doc.text())?;
        let ui_kit = file
            .dependencies
            .into_iter()
            .find(|(name, _)| name == "@acme/ui-kit")
            .and_then(|(_, dependency)| dependency.into_library())
            .ok_or("no library entry")?;
        assert_eq!(file.pins, pins);
        assert_eq!(doc.pins(), pins);
        assert_eq!(ui_kit.version.as_deref(), Some("^1.1.0"));
        assert_eq!(ui_kit.backend, BackendChoice::Maud);
        assert_eq!(ui_kit.output, Path::new("src/ui_kit.rs"));
        assert_eq!(
            doc.dependencies(),
            [
                ("local".to_owned(), Source::Path("../l".to_owned())),
                ("@acme/ui-kit".to_owned(), Source::Range("^1.1.0".to_owned())),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_script_dependency_is_a_bare_range_that_gen_skips() -> Outcome {
        // given a script added to a doc, once fresh and once over a table
        let script = |name: &str, range: &str| Edit {
            name: name.to_owned(),
            source: Source::Range(range.to_owned()),
            kind: Kind::Script,
        };
        let doc = ConfigDoc::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nhtmx = { version = \"^1\" }\n",
        )?;
        let text = doc
            .with_dependency(&script("htmx.org", "^2.0.0"))?
            .with_dependency(&script("alpinejs", "^3.0.0"))?
            .text();

        // then it is written bare and read back as a range
        assert_eq!(
            text,
            "[dependencies]\nhtmx = { version = \"^1\" }\n\"htmx.org\" = \"^2.0.0\"\nalpinejs = \"^3.0.0\"\n"
        );
        let read_back = ConfigDoc::parse(Path::new("sofi.toml"), &text)?;
        assert_eq!(
            read_back.dependencies().get(1),
            Some(&("htmx.org".to_owned(), Source::Range("^2.0.0".to_owned())))
        );
        // and gen has no job for any of the three, not even an error
        let config = Path::new("sofi.toml");
        assert_eq!(parse_config(config, &text, false, None).map_err(debug)?.len(), 0);
        let file: File = toml::from_str(&text)?;
        assert_eq!(file.dependencies.len(), 3);
        Ok(())
    }

    #[test]
    fn a_table_without_output_must_hold_only_a_version() {
        let bad = "[dependencies]\nhtmx = { version = \"^2\", backend = \"maud\" }\n";
        let problems = parse_config(Path::new("sofi.toml"), bad, false, None).err();
        assert!(debug(problems).contains("has no output"));
    }

    #[test]
    fn a_library_over_a_bare_range_becomes_a_table() -> Outcome {
        let doc = ConfigDoc::parse(Path::new("sofi.toml"), "[dependencies]\nlit = \"^3\"\n")?;
        let edit = Edit {
            name: "lit".to_owned(),
            source: Source::Neither,
            kind: Kind::Library { backend: None, output: None },
        };
        assert_eq!(
            doc.with_dependency(&edit)?.text(),
            "[dependencies]\nlit = { version = \"^3\", output = \"src/lit.rs\" }\n"
        );
        Ok(())
    }

    #[test]
    fn a_cached_package_counts_only_with_the_integrity_of_its_pin() -> Outcome {
        // given lit in the cache, installed by a lock with another integrity
        let tmp = tempfile::tempdir()?;
        let cache = Cache::new(tmp.path());
        let lit = cache.package("lit", "3.3.1").ok_or("not a plain name")?;
        let package_json = |into: &Path| std::fs::write(into.join("package.json"), "{}");
        lit.install("sha512-evil", package_json)?;
        let pin = pin("3.3.1", "sha512-real")?;
        let pins = [(PackageName::parse("lit")?, pin.clone())].into();
        let not_cached = || Problem::NotCached { name: "lit".into(), version: "3.3.1".into() };

        // then neither a dependency nor the library counts as fetched
        assert_eq!(cached(&cache, "lit", &pin), Err(not_cached()));
        assert_eq!(pinned_library("lit", "^3", &pins, Some(&cache)), Err(not_cached()));

        // until it holds the pin's integrity
        lit.install("sha512-real", package_json)?;
        assert_eq!(cached(&cache, "lit", &pin), Ok(()));
        assert_eq!(pinned_library("lit", "^3", &pins, Some(&cache)), Ok(lit.path().to_path_buf()));
        Ok(())
    }

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    /// A directory holding the libraries `a` and `b` (manifest
    /// `dist/cem.json`).
    fn libraries() -> std::io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        ["a", "b"].into_iter().try_for_each(|name| write_library(tmp.path(), name))?;
        Ok(tmp)
    }

    /// The library `name` in `dir`, with manifest `dist/cem.json`.
    fn write_library(dir: &Path, name: &str) -> std::io::Result<()> {
        std::fs::create_dir(dir.join(name))?;
        std::fs::write(
            dir.join(name).join("package.json"),
            format!(r#"{{ "name": "{name}", "customElements": "./dist/cem.json" }}"#),
        )
    }

    #[test]
    fn a_custom_elements_field_outside_the_package_is_a_problem() -> Outcome {
        let tmp = tempfile::tempdir()?;
        std::fs::create_dir(tmp.path().join("a"))?;
        let package_json = tmp.path().join("a/package.json");
        std::fs::write(&package_json, r#"{ "name": "a", "customElements": "../b/cem.json" }"#)?;
        let text = "[dependencies]\na = { path = \"a\", output = \"out\" }\n";
        let config = tmp.path().join("sofi.toml");
        let problems = parse_config(&config, text, false, None).err();
        let problem = Box::new(Problem::NoCustomElements { path: package_json });
        assert_eq!(
            problems,
            Some(vec![Problem::Entry { path: config, name: "a".into(), problem }])
        );
        Ok(())
    }

    #[test]
    fn config_entries_are_relative_to_the_config_file() -> Outcome {
        let tmp = libraries()?;
        let config = tmp.path().join("sofi.toml");
        let text = "[dependencies]\na = { path = \"a\", output = \"out\", only = [\"x-*\"], layout = \"modules\" }\n";
        let jobs = parse_config(&config, text, false, None).map_err(debug)?;
        let job = jobs.first().ok_or("no job")?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(job.manifests(), [tmp.path().join("a/dist/cem.json")]);
        assert_eq!(job.target().root(), tmp.path());
        let unknown = parse_config(
            Path::new("sofi.toml"),
            "[dependencies]\na = { colour = 1 }\n",
            false,
            None,
        );
        assert!(matches!(unknown.err().unwrap_or_default().as_slice(), [Problem::Config { .. }]));
        Ok(())
    }

    #[test]
    fn print_features_needs_every_entry_in_the_features_layout() -> Outcome {
        let tmp = libraries()?;
        let config = tmp.path().join("sofi.toml");
        let text = "[dependencies]\na = { path = \"a\", output = \"a\", layout = \"features\" }\nb = { path = \"b\", output = \"b.rs\" }\n";
        assert_eq!(parse_config(&config, text, false, None).map_err(debug)?.len(), 2);
        assert_eq!(
            parse_config(&config, text, true, None).err().unwrap_or_default(),
            [Problem::Entry {
                path: config,
                name: "b".into(),
                problem: Box::new(Problem::PrintFeatures { layout: "file" }),
            }]
        );
        Ok(())
    }
}
