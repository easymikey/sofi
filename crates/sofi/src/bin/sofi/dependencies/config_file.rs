//! The config file `sofi.toml` as written: its `[dependencies]` and `[pins]`,
//! read into [`Job`]s for `sofi gen` and into what `sofi fetch` needs, and
//! edited as a [`ConfigDoc`] by the commands that write it.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use nodejs_semver::Range;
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
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    /// The library directory of a path dependency.
    #[serde(default)]
    path: Option<PathBuf>,
    /// The npm range of a registry dependency.
    #[serde(default)]
    version: Option<String>,
    /// A `.rs` file, or a directory.
    output: PathBuf,
    #[serde(default)]
    types: Option<PathBuf>,
    #[serde(default)]
    backend: BackendChoice,
    #[serde(default)]
    layout: Layout,
    #[serde(default)]
    only: Vec<String>,
    #[serde(default)]
    except: Vec<String>,
    #[serde(default)]
    rename: Vec<RenameRule>,
}

/// The `[pins]` of a config file and the cache their packages are in, when known.
#[derive(Clone, Copy)]
struct Pinned<'a> {
    pins: &'a BTreeMap<PackageName, Pin>,
    cache: Option<&'a Path>,
}

/// The entry of the dependency `name`, its paths relative to `dir`: the
/// manifest is the `customElements` of the library's package.json. A
/// registry dependency's library is the package its pin names in the cache;
/// the dependencies of a path dependency's library must be pinned, and
/// cached when the cache is known.
fn entry(
    dependency: Dependency,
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
        .ok_or(Problem::NoCustomElements { path: package_json })?;
    if is_path {
        pinned_dependencies(&text, pins, cache)?;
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
                .map(|(package, pin)| {
                    let integrity = pin.integrity.as_str().to_owned();
                    (package.to_string(), pin.version.to_string(), integrity)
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

/// The (name, range) of the packages the package.json `text` needs at run
/// time: its `dependencies` and `peerDependencies`.
pub(crate) fn library_dependencies(text: &str) -> Vec<(String, String)> {
    let package: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    ["dependencies", "peerDependencies"]
        .iter()
        .filter_map(|field| package.get(field)?.as_object())
        .flatten()
        .filter_map(|(name, range)| Some((name.clone(), range.as_str()?.to_owned())))
        .collect()
}

/// Whether every runtime dependency of the library whose package.json is
/// `text` is in `pins` and, when `cache` is known, fetched.
fn pinned_dependencies(
    text: &str,
    pins: &BTreeMap<PackageName, Pin>,
    cache: Option<&Path>,
) -> Result<(), Problem> {
    library_dependencies(text).iter().try_for_each(|(name, _)| {
        let pin =
            pins.get(name.as_str()).ok_or_else(|| Problem::NotPinned { name: name.clone() })?;
        cache.map_or(Ok(()), |root| cached(root, name, pin))
    })
}

/// Whether the package `name` at `pin` is fetched into the cache `root`, with
/// the pin's integrity.
fn cached(root: &Path, name: &str, pin: &Pin) -> Result<(), Problem> {
    let version = pin.version.to_string();
    sofi_core::package_dir(root, name, &version)
        .filter(|package| sofi_core::is_verified(package, pin.integrity.as_str()))
        .map(drop)
        .ok_or_else(|| Problem::NotCached { name: name.to_owned(), version })
}

/// The directory in `cache` of the package `name` as `pins` hold it, which
/// must satisfy `range` and be fetched with the pin's integrity.
fn pinned_library(
    name: &str,
    range: &str,
    pins: &BTreeMap<PackageName, Pin>,
    cache: Option<&Path>,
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
    let root = cache.ok_or(Problem::NoCache)?;
    sofi_core::package_dir(root, name, &version)
        .filter(|library| {
            library.join("package.json").is_file()
                && sofi_core::is_verified(library, pin.integrity.as_str())
        })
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
    #[error("needs a path")]
    NoSource,
    /// A dependency has both `path` and `version`.
    #[error("path and version are exclusive")]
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
    dependencies: BTreeMap<String, Dependency>,
    #[serde(default)]
    pins: BTreeMap<PackageName, Pin>,
}

/// The config file `path` with `text`, and the directory its paths are
/// relative to.
fn read_file(path: &Path, text: &str) -> Result<(PathBuf, File), Vec<Problem>> {
    toml::from_str(text)
        .map(|file| (path.parent().map_or_else(PathBuf::new, Path::to_path_buf), file))
        .map_err(|error| {
            vec![Problem::Config { path: path.to_path_buf(), message: error.message().to_owned() }]
        })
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
    cache: Option<&Path>,
) -> Result<Vec<Job>, Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    let named = together(file.dependencies.into_iter().map(|(name, dependency)| {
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
        .filter_map(|(name, dependency)| dependency.path.map(|library| (name, dir.join(library))))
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

/// One `[dependencies]` entry to write: its source, and the `backend` and
/// `output` when given; a new entry gets the default output.
#[derive(Debug, Clone)]
pub(crate) struct Edit {
    pub(crate) name: String,
    pub(crate) source: Source,
    pub(crate) backend: Option<BackendChoice>,
    pub(crate) output: Option<String>,
}

/// The config file as written, comments and layout kept, for the commands
/// that edit it; it reads the same keys as [`File`].
#[derive(Debug, Clone)]
pub(crate) struct ConfigDoc(DocumentMut);

impl ConfigDoc {
    /// The config file `path` with `text`; an empty text is an empty file.
    pub(crate) fn parse(path: &Path, text: &str) -> Result<Self, Error> {
        text.parse().map(Self).map_err(|error: toml_edit::TomlError| Error::config(path, &error))
    }

    /// The `[dependencies]` entries, by name, each with its source.
    pub(crate) fn dependencies(&self) -> Vec<(String, Source)> {
        self.entries(DEPENDENCIES).map(|(name, item)| (name.to_owned(), source_of(item))).collect()
    }

    /// The `[pins]` entries whose name, version and integrity parse.
    pub(crate) fn pins(&self) -> BTreeMap<PackageName, Pin> {
        self.entries(PINS).filter_map(|(name, item)| pin_of(name, item)).collect()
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
        let fresh = !entries.contains_key(&edit.name);
        let entry = entries
            .entry(&edit.name)
            .or_insert(Item::Value(Value::InlineTable(InlineTable::new())))
            .as_table_like_mut()
            .ok_or(Error::NotATable(DEPENDENCIES))?;
        edited(entry, edit, fresh);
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

/// Where the `[dependencies]` entry `item` takes its library from.
fn source_of(item: &Item) -> Source {
    let text = |key| Some(item.as_table_like()?.get(key)?.as_str()?.to_owned());
    match (text(VERSION), text(PATH)) {
        (Some(range), _) => Source::Range(range),
        (None, Some(path)) => Source::Path(path),
        (None, None) => Source::Neither,
    }
}

/// The `[pins]` entry `name` = `item`, when its parts parse.
fn pin_of(name: &str, item: &Item) -> Option<(PackageName, Pin)> {
    let entry = item.as_table_like()?;
    let text = |key| entry.get(key)?.as_str();
    let pin = Pin {
        version: Version::parse(text(VERSION)?).ok()?,
        integrity: Integrity::parse(text(INTEGRITY)?).ok()?,
    };
    Some((PackageName::parse(name).ok()?, pin))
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
    if let Some(backend) = edit.backend {
        set(entry, BACKEND, backend.name());
    }
    if let Some(output) = edit.output.clone().or_else(|| fresh.then(|| default_output(&edit.name)))
    {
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
            backend: Some(BackendChoice::Maud),
            output: None,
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
        let ui_kit = file.dependencies.get("@acme/ui-kit").ok_or("no entry")?;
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
    fn a_cached_package_counts_only_with_the_integrity_of_its_pin() -> Outcome {
        // given lit in the cache, installed by a lock with another integrity
        let cache = tempfile::tempdir()?;
        let dir = cache.path().join("npm").join("lit@3.3.1");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("package.json"), "{}")?;
        std::fs::write(dir.join(sofi_core::INTEGRITY_FILE), "sha512-evil")?;
        let pin = pin("3.3.1", "sha512-real")?;
        let pins = [(PackageName::parse("lit")?, pin.clone())].into();
        let not_cached = || Problem::NotCached { name: "lit".into(), version: "3.3.1".into() };

        // then neither a dependency nor the library counts as fetched
        assert_eq!(cached(cache.path(), "lit", &pin), Err(not_cached()));
        assert_eq!(pinned_library("lit", "^3", &pins, Some(cache.path())), Err(not_cached()));

        // until it holds the pin's integrity
        std::fs::write(dir.join(sofi_core::INTEGRITY_FILE), "sha512-real")?;
        assert_eq!(cached(cache.path(), "lit", &pin), Ok(()));
        assert_eq!(pinned_library("lit", "^3", &pins, Some(cache.path())), Ok(dir));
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
