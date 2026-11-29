//! The config file `sofi.toml` as text: the values it shares with the command
//! line, its `[dependencies]` and `[pins]` read from text, and edited as a
//! [`ConfigDocument`] by the commands that write it. Reading and writing the file
//! are the binary's. The same keys may sit in the `[package.metadata.sofi]`
//! table of a `Cargo.toml`.
use alloc::collections::BTreeMap;
mod vendor;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};
pub(crate) use vendor::Bundles;
pub use vendor::{AssetPath, AssetPathError, Assets};

use sofi_types::cargo_toml::CargoToml;
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::{
    codegen::{Backend, CodegenSettings, Layout, Loader, RenameRule, TagGlob},
    file::{self, File},
    npmrc::Registries,
    package_name::PackageName,
    pin::{Pin, Pins},
    range::{ParseError, Range},
    registry_url::RegistryUrl,
    resolve::{self, Requester, Requirement},
};

/// `name` as a Rust module name.
///
/// # Examples
///
/// ```
/// assert_eq!(sofi_core::config::rust_name("Ui-Kit"), "ui_kit");
/// ```
#[must_use]
pub fn rust_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect()
}

/// The `output` a new entry of the package `name` gets.
///
/// # Examples
///
/// ```
/// # use std::path::Path;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let name = "@acme/ui-kit".parse()?;
/// assert_eq!(sofi_core::config::default_output(&name), Path::new("src/ui_kit.rs"));
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn default_output(name: &PackageName) -> PathBuf {
    let name = name.as_str();
    PathBuf::from(format!("src/{}.rs", rust_name(name.rsplit('/').next().unwrap_or(name))))
}

const DEPENDENCIES: &str = "dependencies";
const PINS: &str = "pins";
const VERSION: &str = "version";
const PATH: &str = "path";
const OUTPUT: &str = "output";
const BACKEND: &str = "backend";
const INTEGRITY: &str = "integrity";

/// One `[dependencies]` entry of the config file as written.
#[derive(Debug, PartialEq, Eq)]
pub enum Dependency {
    /// A library with a Custom Elements Manifest, whose code `sofi gen` writes
    /// to its `output`.
    WithOutput(LibraryGeneration),
    /// An entry `sofi gen` writes no code for: a package without a manifest
    /// (htmx, Alpine), or a library whose code the build script generates; it
    /// has no `output`. It is pinned and vendored, and a registry one is a
    /// root of the resolution with the range it is written with.
    WithoutOutput(Source),
}

impl Dependency {
    /// Returns the generation settings and source of an entry with a configured output.
    #[must_use]
    pub fn into_generation(self) -> Option<LibraryGeneration> {
        match self {
            Self::WithOutput(library) => Some(library),
            Self::WithoutOutput(_) => None,
        }
    }

    /// Where the entry takes its package from.
    #[must_use]
    pub fn into_source(self) -> Source {
        match self {
            Self::WithOutput(library) => library.source,
            Self::WithoutOutput(source) => source,
        }
    }
}

/// A [`Dependency`] that has an `output`.
#[derive(Debug, PartialEq, Eq)]
pub struct LibraryGeneration {
    /// Where its library comes from.
    pub source: Source,
    /// What it generates, with paths as written.
    pub settings: CodegenSettings,
}

/// The keys of an entry written as a table, all optional.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawDependency {
    path: Option<String>,
    version: Option<String>,
    assets: Vec<AssetPath>,
    bundle: Option<AssetPath>,
    output: Option<PathBuf>,
    types: Option<PathBuf>,
    backend: Option<Backend>,
    layout: Option<Layout>,
    loader: Option<Loader>,
    only: Vec<TagGlob>,
    except: Vec<TagGlob>,
    rename: Vec<RenameRule>,
    #[serde(rename = "strip-prefix")]
    strip_prefix: Option<String>,
}

impl RawDependency {
    /// The first key that only means something with an `output`.
    fn output_only_key(&self) -> Option<&'static str> {
        [
            ("types", self.types.is_some()),
            (BACKEND, self.backend.is_some()),
            ("layout", self.layout.is_some()),
            ("loader", self.loader.is_some() && self.bundle.is_none()),
            ("only", !self.only.is_empty()),
            ("except", !self.except.is_empty()),
            ("rename", !self.rename.is_empty()),
            ("strip-prefix", self.strip_prefix.is_some()),
        ]
        .into_iter()
        .find_map(|(key, given)| given.then_some(key))
    }
}

impl TryFrom<RawDependency> for Dependency {
    type Error = Error;

    fn try_from(raw: RawDependency) -> Result<Self, Self::Error> {
        let output_only_key = raw.output_only_key();
        let source = Source::read(raw.path, raw.version.as_deref())?;
        match (raw.output, output_only_key) {
            (Some(output), _) => Ok(Self::WithOutput(LibraryGeneration {
                source,
                settings: CodegenSettings {
                    output,
                    types: raw.types,
                    backend: raw.backend.unwrap_or_default(),
                    layout: raw.layout.unwrap_or_default(),
                    loader: raw.loader.unwrap_or_default(),
                    only: raw.only,
                    except: raw.except,
                    rename: raw.rename,
                    strip_prefix: raw.strip_prefix,
                },
            })),
            (None, Some(key)) => Err(Error::KeyWithoutOutput { key }),
            (None, None) => Ok(Self::WithoutOutput(source)),
        }
    }
}

/// Reads an entry written as a range or as a table.
struct DependencyVisitor;

impl<'de> serde::de::Visitor<'de> for DependencyVisitor {
    type Value = RawDependency;

    fn expecting(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("an npm range or a table")
    }

    fn visit_str<E>(self, v: &str) -> Result<RawDependency, E> {
        Ok(RawDependency { version: Some(v.to_owned()), ..RawDependency::default() })
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<RawDependency, A::Error> {
        serde::Deserialize::deserialize(serde::de::value::MapAccessDeserializer::new(map))
    }
}

/// An entry as written, before its keys are checked against each other.
struct DependencyEntry(RawDependency);

impl<'de> serde::Deserialize<'de> for DependencyEntry {
    /// Reads a script dependency range or a table of [`RawDependency`] keys.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(DependencyVisitor).map(Self)
    }
}

/// Something wrong with the text of the config file.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file is not TOML, or not the TOML of a config file.
    #[error("cannot read {}", path.display())]
    Toml {
        /// The config file.
        path: PathBuf,
        /// What the TOML reader says.
        #[source]
        source: Box<toml::de::Error>,
    },
    /// The config file is not TOML that can be edited.
    #[error("cannot edit {}", path.display())]
    TomlEdit {
        /// The config file.
        path: PathBuf,
        /// What the TOML editor says.
        #[source]
        source: Box<toml_edit::TomlError>,
    },
    /// The config file has no `[dependencies]` table.
    #[error("{} has no {} table", path.display(), Section::Dependencies.in_file(path))]
    #[diagnostic(help("run sofi add <package> to add a library"))]
    NoDependencies {
        /// The config file.
        path: PathBuf,
    },
    /// The `version` of a registry dependency is not an npm range.
    #[error(transparent)]
    Range(#[from] ParseError),
    /// A table without `output` has a key that only means something with one.
    #[error("{key} has no meaning without output")]
    #[diagnostic(help("set output to generate code, or drop {key}"))]
    KeyWithoutOutput {
        /// The key.
        key: &'static str,
    },
    /// A bundle would be served with incompatible loading settings.
    #[error(
        "bundle requires loader = \"bundle\" and assets may only list its companion .min.js.map file"
    )]
    BundleSettings,
    /// The explicitly selected file is not a minified JavaScript bundle.
    #[error("bundle {} must name a .min.js file", path.display())]
    BundleFile {
        /// The selected file.
        path: PathBuf,
    },
    /// The `output` of an entry to write is not UTF-8, so TOML cannot hold it.
    #[error("the output {} is not UTF-8", path.display())]
    OutputNotUtf8 {
        /// The output.
        path: PathBuf,
    },
    /// A dependency has neither `path` nor `version`.
    #[error("it has neither path nor version")]
    #[diagnostic(help("set path to a library folder or version to an npm range"))]
    NoSource,
    /// The `path` or `version` of a dependency is not a string.
    #[error("{key} is not a string")]
    NotAString {
        /// The key.
        key: &'static str,
    },
    /// A dependency has both `path` and `version`.
    #[error("it has both path and version")]
    #[diagnostic(help("keep path for a library folder or version for an npm package"))]
    TwoSources,
    /// `[dependencies]` is a value, so no entry can be written into it.
    #[error("{} of {} is not a table", Section::Dependencies.in_file(path), path.display())]
    DependenciesNotATable {
        /// The config file.
        path: PathBuf,
    },
    /// A key on the way to `[package.metadata.sofi]` is a value, so the config cannot be written.
    #[error("{key} of {} is not a table", path.display())]
    MetadataNotATable {
        /// The `Cargo.toml`.
        path: PathBuf,
        /// The key that holds a value.
        key: &'static str,
    },
}

/// A problem of the text of the config file, and where it is.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Problem {
    /// Of the file as a whole.
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(Error),
    /// Of one `[dependencies]` entry.
    #[error("{}: the entry {name} cannot be used", path.display())]
    Entry {
        /// The config file.
        path: PathBuf,
        /// The dependency key.
        name: String,
        /// What is wrong with it.
        #[source]
        #[diagnostic_source]
        cause: Error,
    },
}

/// The config file as written, its entries not yet checked.
#[derive(Default, serde::Deserialize)]
#[serde(rename = "WrittenFile", deny_unknown_fields)]
struct RawConfig {
    // Absent is told apart from empty, for a clearer error.
    dependencies: Option<BTreeMap<String, DependencyEntry>>,
    #[serde(default)]
    pins: Pins,
}

/// Where the config is written: a `sofi.toml` of its own, or the
/// `[package.metadata.sofi]` table of a `Cargo.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigLocation {
    SofiToml,
    CargoToml,
}

impl ConfigLocation {
    fn of(path: &Path) -> Self {
        match path.file_name().and_then(OsStr::to_str) {
            Some("Cargo.toml") => Self::CargoToml,
            _ => Self::SofiToml,
        }
    }
}

/// A table of the config that commands name in their messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// The entries.
    Dependencies,
    /// The pins.
    Pins,
}

impl Section {
    /// The table as the config file `path` spells it: `[dependencies]` in a
    /// `sofi.toml`, `[package.metadata.sofi.dependencies]` in a `Cargo.toml`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::path::Path;
    /// # use sofi_core::config::Section;
    /// assert_eq!(Section::Pins.in_file(Path::new("sofi.toml")), "[pins]");
    /// assert_eq!(
    ///     Section::Dependencies.in_file(Path::new("app/Cargo.toml")),
    ///     "[package.metadata.sofi.dependencies]"
    /// );
    /// ```
    #[must_use]
    pub fn in_file(self, path: &Path) -> String {
        let key = match self {
            Self::Dependencies => DEPENDENCIES,
            Self::Pins => PINS,
        };
        match ConfigLocation::of(path) {
            ConfigLocation::SofiToml => format!("[{key}]"),
            ConfigLocation::CargoToml => format!("[package.metadata.sofi.{key}]"),
        }
    }
}

/// The config in the file `path` with `text` read as a `T`; none when a
/// `Cargo.toml` has no table for it. The whole text is read, so an error
/// points into the real file.
fn table<T: serde::de::DeserializeOwned>(
    path: &Path,
    text: &str,
) -> Result<Option<T>, toml::de::Error> {
    match ConfigLocation::of(path) {
        ConfigLocation::SofiToml => toml::from_str(text).map(Some),
        ConfigLocation::CargoToml => {
            toml::from_str::<CargoToml<T>>(text).map(CargoToml::into_table)
        }
    }
}

/// The file that holds the config, of `sofi_toml` and the `Cargo.toml` beside
/// it: the `Cargo.toml` when it has a `[package.metadata.sofi]` table, else
/// `sofi_toml`, found or not.
///
/// # Errors
///
/// Both hold the config, or the `Cargo.toml` is not TOML.
///
/// # Examples
///
/// ```
/// use sofi_core::{config::select_config_file, file::File};
///
/// # fn main() -> Result<(), sofi_core::file::Error> {
/// let sofi_toml = File::Missing { path: "sofi.toml".into() };
/// let bytes = b"[package.metadata.sofi.dependencies]\n".to_vec();
/// let cargo_toml = File::Found { path: "Cargo.toml".into(), bytes, mode: None };
/// assert_eq!(select_config_file(sofi_toml, cargo_toml.clone())?, cargo_toml);
/// # Ok(())
/// # }
/// ```
pub fn select_config_file(sofi_toml: File, cargo_toml: File) -> Result<File, file::Error> {
    let File::Found { path, bytes, .. } = &cargo_toml else {
        return Ok(sofi_toml);
    };
    let text =
        core::str::from_utf8(bytes).map_err(|_| file::Error::NotText { path: path.clone() })?;
    let has_sofi_metadata = table::<serde::de::IgnoredAny>(path, text)
        .map_err(|source| file::Error::NotToml { path: path.clone(), source: Box::new(source) })?
        .is_some();
    match (sofi_toml, has_sofi_metadata) {
        (File::Found { path: sofi_toml, .. }, true) => {
            Err(file::Error::BothConfigs { sofi_toml, cargo_toml: path.clone() })
        }
        (_, true) => Ok(cargo_toml),
        (sofi_toml, false) => Ok(sofi_toml),
    }
}

/// The config file, every entry checked.
#[derive(Debug)]
pub struct ConfigEntries {
    bundles: Bundles,
    /// The entries by key.
    pub dependencies: BTreeMap<PackageName, Dependency>,
    /// The `assets` of the entries that list some.
    pub assets: Assets,
    /// The `[pins]`.
    pub pins: Pins,
}

/// The config file `path` with `text`, and the directory its paths are
/// relative to.
///
/// # Errors
///
/// Every problem of the text: it is not TOML, has no `[dependencies]`, or an
/// entry is wrong.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use sofi_core::config::read_file;
///
/// let text = "[dependencies]\nhtmx = \"^2\"\n";
/// let (dir, file) = read_file(Path::new("app/sofi.toml"), text).map_err(|p| format!("{p:?}"))?;
/// assert_eq!(dir, Path::new("app"));
/// assert_eq!(file.dependencies.len(), 1);
/// # Ok::<(), String>(())
/// ```
pub fn read_file(path: &Path, text: &str) -> Result<(PathBuf, ConfigEntries), Vec<Problem>> {
    let raw_config = table::<RawConfig>(path, text).map_err(|source| {
        vec![Problem::File(Error::Toml { path: path.to_path_buf(), source: Box::new(source) })]
    })?;
    let RawConfig { dependencies, pins } = raw_config.unwrap_or_default();
    let dependencies = dependencies
        .ok_or_else(|| vec![Problem::File(Error::NoDependencies { path: path.to_path_buf() })])?;
    let entries = together(
        dependencies
            .into_iter()
            .map(|(name, DependencyEntry(raw))| parse_dependency(path, &name, raw)),
    )?;
    let assets = entries
        .iter()
        .filter(|(_, _, listed, _)| !listed.is_empty())
        .map(|(name, _, listed, _)| (name.clone(), listed.clone()))
        .collect();
    let bundles = Bundles {
        files: entries
            .iter()
            .filter_map(|(name, _, _, bundle)| Some((name.clone(), bundle.clone()?)))
            .collect(),
        roots: entries.iter().map(|(name, ..)| name.clone()).collect(),
    };
    let entries = entries.into_iter().map(|(name, dependency, ..)| (name, dependency));
    let file = ConfigEntries { dependencies: entries.collect(), assets, bundles, pins };
    Ok((path.parent().map(Path::to_path_buf).unwrap_or_default(), file))
}

/// The entry `name` of the config file `path` written as `raw`, checked, with
/// the `assets` it lists.
type CheckedEntry = (PackageName, Dependency, Vec<AssetPath>, Option<AssetPath>);

fn parse_dependency(
    path: &Path,
    key: &str,
    mut raw: RawDependency,
) -> Result<CheckedEntry, Vec<Problem>> {
    let entry =
        |cause| vec![Problem::Entry { path: path.to_path_buf(), name: key.to_owned(), cause }];
    let name = key.parse::<PackageName>().map_err(|cause| entry(Error::from(cause)))?;
    let valid_assets = |bundle: &AssetPath| match raw.assets.as_slice() {
        [] => true,
        [map] => map.as_path() == bundle.as_path().with_extension("js.map"),
        _ => false,
    };
    if let Some(bundle) = &raw.bundle
        && (raw.loader != Some(Loader::Bundle) || !valid_assets(bundle))
    {
        return Err(entry(Error::BundleSettings));
    }
    if let Some(bundle) = raw.bundle.as_ref().filter(|bundle| {
        !bundle
            .as_path()
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|s| s.ends_with(".min.js"))
    }) {
        return Err(entry(Error::BundleFile { path: bundle.as_path().to_owned() }));
    }
    let bundle = raw.bundle.clone();
    let assets = core::mem::take(&mut raw.assets);
    Dependency::try_from(raw).map(|dependency| (name, dependency, assets, bundle)).map_err(entry)
}

/// The values of `results`, or every problem of the failed ones.
///
/// # Errors
///
/// Any failed input returns `Err`, including a failure with no problems.
/// Problems from all failed inputs appear in order.
///
/// # Examples
///
/// ```
/// use sofi_core::config::together;
///
/// let all = [Ok(1), Err(vec!["a"]), Err(vec!["b"])];
/// assert_eq!(together(all.into_iter()), Err(vec!["a", "b"]));
///
/// let no_details = [Ok(1), Err(Vec::<&str>::new()), Ok(2)];
/// assert_eq!(together(no_details.into_iter()), Err(vec![]));
/// ```
pub fn together<T, E>(results: impl Iterator<Item = Result<T, Vec<E>>>) -> Result<Vec<T>, Vec<E>> {
    let mut results = results; // mut: by_ref preserves the remaining results after collect reaches an error.
    results.by_ref().collect::<Result<_, _>>().map_err(|first_problems| {
        first_problems.into_iter().chain(results.filter_map(Result::err).flatten()).collect()
    })
}

/// The path dependencies of the config file `path` with `text`, as their key
/// and library directory, and the `[pins]`; nothing is read.
///
/// # Errors
///
/// The problems [`read_file`] finds.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use sofi_core::config::fetch_entries;
///
/// let text = "[dependencies]\nlocal = { path = \"../l\", output = \"l.rs\" }\n";
/// let entries = fetch_entries(Path::new("sofi.toml"), text).map_err(|p| format!("{p:?}"))?;
/// assert_eq!(entries.libraries.len(), 1);
/// assert!(entries.pins.is_empty());
/// # Ok::<(), String>(())
/// ```
pub fn fetch_entries(path: &Path, text: &str) -> Result<FetchEntries, Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    let libraries = file
        .dependencies
        .into_iter()
        .filter_map(|(name, dependency)| match dependency.into_source() {
            Source::Path(library) => Some((name, dir.join(library))),
            Source::Registry(_) => None,
        })
        .collect();
    Ok(FetchEntries { libraries, bundles: file.bundles, assets: file.assets, pins: file.pins })
}

/// The path dependencies, by key and library directory, the `assets` of every
/// entry, and the pins of a config file.
///
/// # Examples
///
/// ```
/// # use sofi_core::config::FetchEntries;
/// let entries = FetchEntries::default();
/// assert!(entries.libraries.is_empty() && entries.pins.is_empty());
/// ```
#[derive(Debug, Default)]
pub struct FetchEntries {
    pub(crate) bundles: Bundles,
    /// Each path dependency: its key and library directory.
    pub libraries: Vec<(PackageName, PathBuf)>,
    /// The paths each entry lists to copy as they are.
    pub assets: Assets,
    /// The `[pins]`.
    pub pins: Pins,
}

/// A config read for the resolver: the directory its paths are relative to,
/// the registry packages its libraries ask for, its pins, and the registries
/// the `.npmrc` beside the config file names.
///
/// A script entry (`htmx = "^2"`) is kept by neither: the config file reader
/// drops its range.
#[derive(Debug)]
#[must_use = "a config does nothing until the plan goes on from it"]
pub struct Config {
    dir: PathBuf,
    requirements: resolve::Requirements,
    preferred_versions: resolve::PreferredVersions,
    registries: Registries,
}

impl Config {
    /// A config with no entries, for a project whose file is not there yet.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{config::Config, npmrc::Registries};
    /// assert!(Config::empty("app".into(), Registries::default()).requirements().is_empty());
    /// ```
    pub const fn empty(dir: PathBuf, registries: Registries) -> Self {
        Self { dir, requirements: Vec::new(), preferred_versions: BTreeMap::new(), registries }
    }

    /// The config file `path` with `text`, and the `registries` of the `.npmrc` beside it.
    ///
    /// # Errors
    ///
    /// Every problem [`read_file`] finds, and the entries whose key is no package name.
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::path::Path;
    /// # use sofi_core::{config::Config, npmrc::Registries};
    /// let text = "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n";
    /// let config = Config::read(Path::new("app/sofi.toml"), text, Registries::default())
    ///     .map_err(|p| format!("{p:?}"))?;
    /// assert_eq!(config.requirements().len(), 1);
    /// # Ok::<(), String>(())
    /// ```
    pub fn read(path: &Path, text: &str, registries: Registries) -> Result<Self, Vec<Problem>> {
        let (dir, file) = read_file(path, text)?;
        let requirements = file
            .dependencies
            .into_iter()
            .filter_map(registry_entry)
            .map(|(name, range)| (name, Requirement { range, by: Requester::Project }))
            .collect();
        let preferred_versions = file.pins.versions();
        Ok(Self { dir, requirements, preferred_versions, registries })
    }

    /// The same config with `scope` sent to `registry` as well: all a pure
    /// step may change of what `.npmrc` answered. It adds or moves one scope;
    /// it cannot drop a registry or touch a token.
    pub fn scoped(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { registries: self.registries.scoped(scope, registry), ..self }
    }

    /// The registries and tokens of the `.npmrc` beside the config file.
    #[must_use]
    pub const fn registries(&self) -> &Registries {
        &self.registries
    }

    /// The directory the file is in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The requirements the resolution starts from.
    #[must_use]
    pub fn requirements(&self) -> &[(PackageName, Requirement)] {
        &self.requirements
    }

    /// Returns the pinned versions the resolver tries first when they satisfy its ranges.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{config::Config, npmrc::Registries};
    /// let config = Config::empty("app".into(), Registries::default());
    /// assert!(config.preferred_versions().is_empty());
    /// ```
    #[must_use]
    pub const fn preferred_versions(&self) -> &resolve::PreferredVersions {
        &self.preferred_versions
    }
}

/// The entry of a library that comes from a registry: its key and range.
fn registry_entry((key, dependency): (PackageName, Dependency)) -> Option<(PackageName, Range)> {
    match dependency.into_source() {
        Source::Registry(range) => Some((key, range)),
        Source::Path(_) => None,
    }
}

/// Where a `[dependencies]` entry takes its library from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// An npm package of the registry, in this range.
    Registry(Range),
    /// A library directory, relative to the config file.
    Path(String),
}

impl Source {
    /// The source of an entry with the keys `path` and `version`: exactly one
    /// of them, the version an npm range. Both readers of the config file
    /// decide through this.
    fn read(path: Option<String>, version: Option<&str>) -> Result<Self, Error> {
        match (path, version) {
            (Some(path), None) => Ok(Self::Path(path)),
            (None, Some(range)) => Ok(Self::Registry(range.parse::<Range>()?)),
            (None, None) => Err(Error::NoSource),
            (Some(_), Some(_)) => Err(Error::TwoSources),
        }
    }
}

/// What an entry to write does with its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceEdit {
    /// The entry's source stays as it is.
    Keep,
    /// The entry takes this source, and no other.
    Set(Source),
}

/// What an entry to write is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyKind {
    /// Code is generated: the `backend` and `output` when given; a new entry
    /// gets the default output.
    Library {
        /// The backend to write, when given.
        backend: Option<Backend>,
        /// The output to write, when given.
        output: Option<PathBuf>,
    },
    /// A script to vendor: written as a bare range, without `output`.
    Script,
    /// A library whose code the build script generates: written without `output`.
    BuildScript,
}

/// One `[dependencies]` entry to write: its source and what it is for.
#[derive(Debug, Clone)]
pub struct DependencyEdit {
    /// The dependency key.
    pub name: PackageName,
    /// What the entry does with its source.
    pub source: SourceEdit,
    /// What the entry is for.
    pub kind: DependencyKind,
}

/// The config file as written, comments and layout kept, for the commands
/// that edit it; it reads the same keys as [`ConfigEntries`].
#[derive(Debug, Clone)]
pub struct ConfigDocument {
    doc: DocumentMut,
    pins: Pins,
    /// The config file, to name in the problems of its entries.
    path: PathBuf,
    location: ConfigLocation,
}

/// The `[pins]` of a config file alone.
#[derive(Default, serde::Deserialize)]
struct PinsOnly {
    #[serde(default)]
    pins: Pins,
}

impl ConfigDocument {
    /// The config file `path` with `text`; an empty text is an empty file. A
    /// pin that does not parse is an error, so no edit drops it silently.
    ///
    /// # Errors
    ///
    /// The text is not TOML, or its pins are wrong.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use sofi_core::config::ConfigDocument;
    ///
    /// # fn main() -> Result<(), sofi_core::config::Error> {
    /// let doc = ConfigDocument::parse(Path::new("sofi.toml"), "# c\n[dependencies]\n")?;
    /// assert_eq!(doc.text(), "# c\n[dependencies]\n");
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(path: &Path, text: &str) -> Result<Self, Error> {
        let doc: DocumentMut = text.parse().map_err(|source| Error::TomlEdit {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
        let pins = table::<PinsOnly>(path, text)
            .map_err(|source| Error::Toml { path: path.to_path_buf(), source: Box::new(source) })?;
        let PinsOnly { pins } = pins.unwrap_or_default();
        Ok(Self { doc, pins, path: path.to_path_buf(), location: ConfigLocation::of(path) })
    }

    /// The `[dependencies]` entries, by name, each with its source, chosen as
    /// `sofi gen` chooses it; every entry without exactly one is a problem. A
    /// `path` or `version` of the wrong type is a problem here, a TOML type
    /// error in `sofi gen`.
    ///
    /// # Errors
    ///
    /// The problems of the entries that have no single source.
    pub fn dependencies(&self) -> Result<Vec<(String, Source)>, Vec<Problem>> {
        together(self.entries(DEPENDENCIES).map(|(name, item)| source_of(&self.path, name, item)))
    }

    /// The names of the `[dependencies]` entries, whatever is wrong with them.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.entries(DEPENDENCIES).map(|(name, _)| name.to_owned()).collect()
    }

    /// The `[pins]` entries.
    #[must_use]
    pub fn pins(&self) -> Pins {
        self.pins.clone()
    }

    /// The `output` of the entry `name`.
    #[must_use]
    pub fn output_of(&self, name: &str) -> Option<String> {
        let entry = self.root()?.get(DEPENDENCIES)?.as_table_like()?.get(name)?.as_table_like()?;
        Some(entry.get(OUTPUT)?.as_str()?.to_owned())
    }

    /// The doc with the entry `edit` describes, created when missing.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is not a table, or the output is not UTF-8.
    pub fn with_dependency(mut self, edit: &DependencyEdit) -> Result<Self, Error> {
        let path = self.path.clone();
        let entries = self
            .root_mut()?
            .entry(DEPENDENCIES)
            .or_insert(toml_edit::table())
            .as_table_like_mut()
            .ok_or_else(|| Error::DependenciesNotATable { path: path.clone() })?;
        edit_entries(entries, edit, &path)?;
        Ok(self)
    }

    /// The doc without the entry `name`.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is missing or not a table.
    pub fn without_dependency(mut self, name: &str) -> Result<Self, Error> {
        let path = self.path.clone();
        let entries = self
            .root_mut()?
            .get_mut(DEPENDENCIES)
            .and_then(Item::as_table_like_mut)
            .ok_or(Error::DependenciesNotATable { path })?;
        drop(entries.remove(name));
        Ok(self)
    }

    /// The doc with its `[pins]` replaced by `pins`, where they were; no pins
    /// add no table.
    #[must_use]
    pub fn with_pins(mut self, pins: &Pins) -> Self {
        // `parse` has read the path to the root as tables, so it is there to write.
        drop(self.root_mut().map(|root| set_pins(root, pins)));
        self.pins = pins.clone();
        self
    }

    /// The text of the doc, with the comments and layout it was read with.
    #[must_use]
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The table the config keys are in: the document, or the metadata table
    /// of a `Cargo.toml`.
    fn root(&self) -> Option<&dyn TableLike> {
        match self.location {
            ConfigLocation::SofiToml => Some(self.doc.as_table()),
            ConfigLocation::CargoToml => ["package", "metadata", "sofi"]
                .into_iter()
                .try_fold(self.doc.as_item(), Item::get)?
                .as_table_like(),
        }
    }

    /// [`root`](Self::root) to write into, created when missing.
    fn root_mut(&mut self) -> Result<&mut dyn TableLike, Error> {
        let document: &mut dyn TableLike = self.doc.as_table_mut();
        match self.location {
            ConfigLocation::SofiToml => Ok(document),
            ConfigLocation::CargoToml => ["package", "metadata", "sofi"]
                .into_iter()
                .try_fold(document, |parent, key| child(parent, key, &self.path)),
        }
    }

    /// The `(key, item)` pairs of the table `key`, none when it is missing.
    fn entries(&self, key: &'static str) -> impl Iterator<Item = (&str, &Item)> {
        self.root()
            .and_then(|root| root.get(key))
            .and_then(Item::as_table_like)
            .into_iter()
            .flat_map(TableLike::iter)
    }
}

/// Writes `edit` into the `[dependencies]` table `entries`.
fn edit_entries(
    entries: &mut dyn TableLike,
    edit: &DependencyEdit,
    path: &Path,
) -> Result<(), Error> {
    let state = entries.get(edit.name.as_str()).map(Entry::of).unwrap_or(Entry::Missing);
    if let Some(range) = bare_range(edit, &state) {
        drop(entries.insert(edit.name.as_str(), value(range)));
        return Ok(());
    }
    // A bare range has no output yet, as a new entry has none.
    let needs_default_output = !matches!(state, Entry::Table);
    if let Entry::Bare(range) = state {
        let table: InlineTable = [(VERSION, range)].into_iter().collect();
        drop(entries.insert(edit.name.as_str(), Item::Value(Value::InlineTable(table))));
    }
    let entry = entries
        .entry(edit.name.as_str())
        .or_insert(Item::Value(Value::InlineTable(InlineTable::new())))
        .as_table_like_mut()
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_path_buf() })?;
    apply_dependency_edit(entry, edit, needs_default_output)
}

/// What a `[dependencies]` entry is before an edit.
enum Entry {
    /// No entry of that key.
    Missing,
    /// A bare range.
    Bare(String),
    /// A table.
    Table,
}

impl Entry {
    /// The entry an existing `item` is.
    fn of(item: &Item) -> Self {
        item.as_str().map(|range| Self::Bare(range.to_owned())).unwrap_or(Self::Table)
    }
}

/// The bare range `edit` writes when it is a script whose entry is missing or
/// already bare.
fn bare_range(edit: &DependencyEdit, state: &Entry) -> Option<String> {
    match (&edit.kind, &edit.source, state) {
        (
            DependencyKind::Script,
            SourceEdit::Set(Source::Registry(range)),
            Entry::Missing | Entry::Bare(_),
        ) => Some(range.to_string()),
        (DependencyKind::Script, SourceEdit::Set(_) | SourceEdit::Keep, Entry::Bare(range)) => {
            Some(range.clone())
        }
        (DependencyKind::Library { .. } | DependencyKind::BuildScript, ..)
        | (DependencyKind::Script, _, Entry::Missing | Entry::Table) => None,
    }
}

/// The key `name` and the source of the `[dependencies]` entry `item` of the
/// config file `config`: a bare range, or the `path` and `version` of a table.
fn source_of(config: &Path, name: &str, item: &Item) -> Result<(String, Source), Vec<Problem>> {
    source_in(item).map(|source| (name.to_owned(), source)).map_err(|problem| {
        vec![Problem::Entry { path: config.to_path_buf(), name: name.to_owned(), cause: problem }]
    })
}

/// The source of the entry `item`.
fn source_in(item: &Item) -> Result<Source, Error> {
    let path = text_of(item, PATH)?.map(str::to_owned);
    let version = match item.as_str() {
        Some(range) => Some(range),
        None => text_of(item, VERSION)?,
    };
    Source::read(path, version)
}

/// The string under `key` in the table `item`; none when the key is missing.
fn text_of<'a>(item: &'a Item, key: &'static str) -> Result<Option<&'a str>, Error> {
    item.as_table_like()
        .and_then(|table| table.get(key))
        .map(|value| value.as_str().ok_or(Error::NotAString { key }))
        .transpose()
}

/// Replaces the `[pins]` of `root` with `pins`, where they were, else beside
/// `[dependencies]`; no pins add no table.
fn set_pins(root: &mut dyn TableLike, pins: &Pins) {
    let table: Table = pins.iter().map(|(name, pin)| (name.as_str(), pin_item(pin))).collect();
    let existing_pins = root.get(PINS);
    let position = [existing_pins, root.get(DEPENDENCIES)]
        .into_iter()
        .flatten()
        .find_map(|item| item.as_table().and_then(Table::position));
    let omit_empty_table = pins.is_empty() && existing_pins.is_none();
    drop((!omit_empty_table).then(|| root.insert(PINS, Item::Table(placed(table, position)))));
}

/// The table `key` of `parent` in the `Cargo.toml` `path`, created when
/// missing; an error naming `key` when it holds a value.
fn child<'a>(
    parent: &'a mut dyn TableLike,
    key: &'static str,
    path: &Path,
) -> Result<&'a mut dyn TableLike, Error> {
    parent
        .entry(key)
        .or_insert(toml_edit::table())
        .as_table_like_mut()
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_path_buf(), key })
}

/// `table` at the document `position` of the table it replaces, so it stays
/// where it was in the file.
fn placed(mut table: Table, position: Option<isize>) -> Table {
    table.set_position(position);
    table
}

/// `pin` as an inline table.
fn pin_item(pin: &Pin) -> Item {
    let fields = [(VERSION, pin.version.to_string()), (INTEGRITY, pin.integrity.to_string())];
    Item::Value(Value::InlineTable(fields.into_iter().collect()))
}

/// Writes `edit` into its `entry`; a new table also gets the default output.
fn apply_dependency_edit(
    entry: &mut dyn TableLike,
    edit: &DependencyEdit,
    needs_default_output: bool,
) -> Result<(), Error> {
    // An entry has one source: the new one replaces the other key.
    match &edit.source {
        SourceEdit::Set(Source::Registry(range)) => {
            drop(entry.remove(PATH));
            set(entry, VERSION, range.as_str());
        }
        SourceEdit::Set(Source::Path(path)) => {
            drop(entry.remove(VERSION));
            set(entry, PATH, path);
        }
        SourceEdit::Keep => {}
    }
    let (backend, output) = match &edit.kind {
        DependencyKind::Library { backend, output } => (backend, output),
        DependencyKind::BuildScript => {
            drop(entry.get("bundle").is_none().then(|| entry.remove("loader")));
            [OUTPUT, BACKEND, "types", "layout", "only", "except", "rename", "strip-prefix"]
                .into_iter()
                .fold((), |(), key| drop(entry.remove(key)));
            return Ok(());
        }
        DependencyKind::Script => return Ok(()),
    };
    if let Some(backend) = backend {
        set(entry, BACKEND, backend.name());
    }
    output
        .clone()
        .or_else(|| needs_default_output.then(|| default_output(&edit.name)))
        .map(|path| {
            let text = path.to_str().ok_or_else(|| Error::OutputNotUtf8 { path: path.clone() })?;
            set(entry, OUTPUT, text);
            Ok(())
        })
        .unwrap_or(Ok(()))
}

fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    drop(table.insert(key, value(text)));
}

#[cfg(test)]
mod tests {
    use core::{error::Error, fmt::Debug};

    use rstest::rstest;

    use super::{
        super::{integrity::Integrity, range::Version},
        Error as ConfigError, *,
    };

    type Outcome = Result<(), Box<dyn Error>>;

    /// The pin of `version` with `integrity`.
    fn pin(version: &str, integrity: &str) -> Result<Pin, Box<dyn Error>> {
        Ok(Pin { version: Version::parse(version)?, integrity: integrity.parse::<Integrity>()? })
    }

    /// `@acme/ui-kit@^1.1.0` added with maud to a doc with one path entry,
    /// and lit pinned.
    fn edited() -> Result<(ConfigDocument, Pins), Box<dyn Error>> {
        let doc = ConfigDocument::parse(
            Path::new("sofi.toml"),
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n",
        )?;
        let edit = DependencyEdit {
            name: "@acme/ui-kit".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1.1.0".parse::<Range>()?)),
            kind: DependencyKind::Library { backend: Some(Backend::Maud), output: None },
        };
        let pins = Pins::from_iter([(
            "lit".parse::<PackageName>()?,
            pin(
                "3.3.1",
                "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            )?,
        )]);
        Ok((doc.with_dependency(&edit)?.with_pins(&pins), pins))
    }

    #[test]
    fn a_script_is_a_root_of_the_resolution() -> Outcome {
        let text =
            "[dependencies]\nhtmx = \"^2\"\nlit = { version = \"^3\", output = \"lit.rs\" }\n";
        let config = Config::read(Path::new("sofi.toml"), text, Registries::default())
            .map_err(|p| format!("{p:?}"))?;
        let names: Vec<_> =
            config.requirements().iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!(names, ["htmx", "lit"]);
        Ok(())
    }

    #[rstest]
    #[case::path("ui = { path = \"ui\" }\n", || Ok(Dependency::WithoutOutput(Source::Path("ui".to_owned()))))]
    #[case::registry("ui = { version = \"^2\" }\n", || Ok(Dependency::WithoutOutput(Source::Registry("^2".parse()?))))]
    fn a_source_without_output_has_no_configured_generation(
        #[case] entry: &str,
        #[case] expected: fn() -> Result<Dependency, ParseError>,
    ) -> Outcome {
        let text = format!("[dependencies]\n{entry}");
        let (_, file) = read_file(Path::new("sofi.toml"), &text).map_err(debug)?;
        assert_eq!(file.dependencies.into_values().collect::<Vec<_>>(), [expected()?]);
        Ok(())
    }

    #[rstest]
    #[case::types("types = \"t\"", "types")]
    #[case::backend("backend = \"maud\"", "backend")]
    #[case::layout("layout = \"modules\"", "layout")]
    #[case::loader("loader = \"bundle\"", "loader")]
    #[case::only("only = [\"a-*\"]", "only")]
    #[case::except("except = [\"a-*\"]", "except")]
    #[case::rename("rename = [\"a-*=b-*\"]", "rename")]
    fn a_key_that_needs_an_output_is_an_error_without_one(
        #[case] key_value: &str,
        #[case] key: &'static str,
    ) {
        let path = Path::new("sofi.toml");
        let text = format!("[dependencies]\nui = {{ path = \"ui\", {key_value} }}\n");
        let entry = Problem::Entry {
            path: path.to_path_buf(),
            name: "ui".to_owned(),
            cause: ConfigError::KeyWithoutOutput { key },
        };
        assert_eq!(read_file(path, &text).err(), Some(vec![entry]));
    }

    #[rstest]
    #[case::plain("dist/assets", "dist/assets")]
    #[case::dot_slash("./dist/assets", "dist/assets")]
    #[case::file("dist/a.svg", "dist/a.svg")]
    fn a_relative_path_is_an_asset(#[case] text: &str, #[case] kept: &str) -> Outcome {
        assert_eq!(text.parse::<AssetPath>()?.as_path(), Path::new(kept));
        Ok(())
    }

    #[rstest]
    #[case::empty("", AssetPathError::Empty)]
    #[case::dot(".", AssetPathError::Empty)]
    #[case::absolute("/dist", AssetPathError::Absolute { path: "/dist".to_owned() })]
    #[case::parent("../dist", AssetPathError::Parent { path: "../dist".to_owned() })]
    #[case::inside("a/../b", AssetPathError::Parent { path: "a/../b".to_owned() })]
    fn a_path_that_is_not_inside_the_package_is_no_asset(
        #[case] text: &str,
        #[case] expected: AssetPathError,
    ) {
        assert_eq!(text.parse::<AssetPath>(), Err(expected));
    }

    #[rstest]
    #[case::script("ui = { version = \"^2\", assets = [\"dist/assets\"] }\n")]
    #[case::library("ui = { path = \"ui\", output = \"ui.rs\", assets = [\"dist/assets\"] }\n")]
    fn an_entry_lists_the_assets_to_vendor(#[case] entry: &str) -> Outcome {
        let text = format!("[dependencies]\n{entry}");
        let (_, file) = read_file(Path::new("sofi.toml"), &text).map_err(debug)?;
        assert_eq!(file.assets, Assets::from([("ui".parse()?, vec!["dist/assets".parse()?])]));
        Ok(())
    }

    #[test]
    fn the_assets_of_the_metadata_table_are_read_like_those_of_a_sofi_toml() -> Outcome {
        let text =
            "[package.metadata.sofi.dependencies]\nui = { version = \"^2\", assets = [\"a\"] }\n";
        let (_, file) = read_file(Path::new("Cargo.toml"), text).map_err(debug)?;
        assert_eq!(file.assets, Assets::from([("ui".parse()?, vec!["a".parse()?])]));
        Ok(())
    }

    #[test]
    fn an_asset_outside_the_package_is_a_problem_of_the_file() {
        let text = "[dependencies]\nui = { version = \"^2\", assets = [\"../a\"] }\n";
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn an_entry_written_again_keeps_its_assets() -> Outcome {
        let doc = ConfigDocument::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nui = { version = \"^1\", assets = [\"dist/assets\"] }\n",
        )?;
        let edit = DependencyEdit {
            name: "ui".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1.1.0".parse::<Range>()?)),
            kind: DependencyKind::Library { backend: Some(Backend::Maud), output: None },
        };
        let text = doc.with_dependency(&edit)?.text();
        assert!(text.contains(r#"assets = ["dist/assets"]"#), "{text}");
        Ok(())
    }

    #[test]
    fn a_new_entry_and_the_pins_are_written_as_inline_tables() -> Outcome {
        insta::assert_snapshot!(edited()?.0.text());
        Ok(())
    }

    #[test]
    fn what_the_doc_writes_the_reader_reads_back() -> Outcome {
        let (doc, pins) = edited()?;
        let (_, file) = read_file(Path::new("sofi.toml"), &doc.text()).map_err(debug)?;
        let ui_kit = file
            .dependencies
            .into_iter()
            .find(|(name, _)| name.as_str() == "@acme/ui-kit")
            .and_then(|(_, dependency)| dependency.into_generation())
            .ok_or("no library entry")?;
        assert_eq!(file.pins, pins);
        assert_eq!(doc.pins(), pins);
        assert_eq!(ui_kit.source, Source::Registry("^1.1.0".parse::<Range>()?));
        assert_eq!(ui_kit.settings.backend, Backend::Maud);
        assert_eq!(ui_kit.settings.output, Path::new("src/ui_kit.rs"));
        assert_eq!(
            doc.dependencies().map_err(debug)?,
            [
                ("local".to_owned(), Source::Path("../l".to_owned())),
                ("@acme/ui-kit".to_owned(), Source::Registry("^1.1.0".parse::<Range>()?)),
            ]
        );
        Ok(())
    }

    /// The doc reader of `text`, whose one entry is `both`, gives `problem`.
    fn doc_reader_gives(text: &str, problem: ConfigError) -> Outcome {
        let config = Path::new("sofi.toml");
        let entry =
            Problem::Entry { path: config.to_path_buf(), name: "both".to_owned(), cause: problem };
        assert_eq!(ConfigDocument::parse(config, text)?.dependencies().err(), Some(vec![entry]));
        Ok(())
    }

    #[rstest]
    #[case::version("[dependencies]\nboth = { version = 1, output = \"o.rs\" }\n", VERSION)]
    #[case::path("[dependencies]\nboth = { path = 1, output = \"o.rs\" }\n", PATH)]
    fn a_key_that_is_not_a_string_is_reported_as_one(
        #[case] text: &str,
        #[case] key: &'static str,
    ) -> Outcome {
        doc_reader_gives(text, ConfigError::NotAString { key })
    }

    #[test]
    fn a_registry_source_replaces_the_path_of_an_entry() -> Outcome {
        let doc = ConfigDocument::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nlocal = { path = \"../l\", output = \"l.rs\" }\n",
        )?;
        let edit = DependencyEdit {
            name: "local".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1".parse::<Range>()?)),
            kind: DependencyKind::Library { backend: None, output: None },
        };
        let text = doc.with_dependency(&edit)?.text();
        insta::assert_snapshot!(text);
        assert_eq!(
            ConfigDocument::parse(Path::new("sofi.toml"), &text)?.dependencies().map_err(debug)?,
            [("local".to_owned(), Source::Registry("^1".parse::<Range>()?))]
        );
        Ok(())
    }

    /// The edit that adds the script `name` at `range`.
    fn script(name: &str, range: &str) -> Result<DependencyEdit, ParseError> {
        let name = name.parse::<PackageName>()?;
        range.parse::<Range>().map(|range| DependencyEdit {
            name,
            source: SourceEdit::Set(Source::Registry(range)),
            kind: DependencyKind::Script,
        })
    }

    #[test]
    fn a_built_entry_drops_the_keys_of_generated_code() -> Outcome {
        let doc = ConfigDocument::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\", backend = \"maud\", loader = \"bundle\", only = [\"x-*\"], strip-prefix = \"x-\" }\n",
        )?;
        let edit = DependencyEdit {
            name: "lit".parse::<PackageName>()?,
            source: SourceEdit::Keep,
            kind: DependencyKind::BuildScript,
        };
        let text = doc.with_dependency(&edit)?.text();
        insta::assert_snapshot!(text);
        assert_eq!(
            ConfigDocument::parse(Path::new("sofi.toml"), &text)?.dependencies().map_err(debug)?,
            [("lit".to_owned(), Source::Registry("^3".parse::<Range>()?))]
        );
        Ok(())
    }

    #[test]
    fn a_script_dependency_is_a_bare_range_that_gen_skips() -> Outcome {
        // given a script added to a doc, once fresh and once over a table
        let doc = ConfigDocument::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nhtmx = { version = \"^1\" }\n",
        )?;
        let text = doc
            .with_dependency(&script("htmx.org", "^2.0.0")?)?
            .with_dependency(&script("alpinejs", "^3.0.0")?)?
            .text();

        // then it is written bare and read back as a range
        insta::assert_snapshot!(text);
        let read_back = ConfigDocument::parse(Path::new("sofi.toml"), &text)?;
        let read_back = read_back.dependencies().map_err(debug)?;
        assert_eq!(
            read_back.get(1),
            Some(&("htmx.org".to_owned(), Source::Registry("^2.0.0".parse::<Range>()?)))
        );
        // and all three are entries of the file
        let (_, file) = read_file(Path::new("sofi.toml"), &text).map_err(debug)?;
        assert_eq!(file.dependencies.len(), 3);
        Ok(())
    }

    #[test]
    fn a_key_that_is_no_package_name_is_an_error_of_its_entry() -> Outcome {
        let path = Path::new("sofi.toml");
        let text = "[dependencies]\n\"a/b\" = \"^1\"\n";
        let cause = "a/b".parse::<PackageName>().err().ok_or("parsed")?;
        let entry = Problem::Entry {
            path: path.to_path_buf(),
            name: "a/b".to_owned(),
            cause: cause.into(),
        };
        assert_eq!(read_file(path, text).err(), Some(vec![entry]));
        Ok(())
    }

    #[test]
    fn a_library_over_a_bare_range_becomes_a_table() -> Outcome {
        let doc = ConfigDocument::parse(Path::new("sofi.toml"), "[dependencies]\nlit = \"^3\"\n")?;
        let edit = DependencyEdit {
            name: "lit".parse::<PackageName>()?,
            source: SourceEdit::Keep,
            kind: DependencyKind::Library { backend: None, output: None },
        };
        insta::assert_snapshot!(doc.with_dependency(&edit)?.text());
        Ok(())
    }

    const METADATA: &str = "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\nlocal = { path = \"../l\", output = \"l.rs\" }\n";

    fn found(path: &str, text: &str) -> File {
        File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None }
    }

    fn missing(path: &str) -> File {
        File::Missing { path: path.into() }
    }

    #[rstest]
    #[case::only_sofi_toml(
        found("sofi.toml", "x"),
        missing("Cargo.toml"),
        Ok(found("sofi.toml", "x"))
    )]
    #[case::only_metadata(
        missing("sofi.toml"),
        found("Cargo.toml", METADATA),
        Ok(found("Cargo.toml", METADATA))
    )]
    #[case::no_table(
        found("sofi.toml", "x"),
        found("Cargo.toml", "[package]\nname = \"app\"\n"),
        Ok(found("sofi.toml", "x"))
    )]
    #[case::both(
        found("sofi.toml", "x"),
        found("Cargo.toml", METADATA),
        Err(file::Error::BothConfigs {
            sofi_toml: "sofi.toml".into(),
            cargo_toml: "Cargo.toml".into(),
        })
    )]
    #[case::neither(missing("sofi.toml"), missing("Cargo.toml"), Ok(missing("sofi.toml")))]
    fn the_config_is_the_file_that_holds_it(
        #[case] sofi_toml: File,
        #[case] cargo_toml: File,
        #[case] expected: Result<File, file::Error>,
    ) {
        assert_eq!(select_config_file(sofi_toml, cargo_toml), expected);
    }

    #[test]
    fn the_metadata_table_reads_as_a_config_file() -> Outcome {
        let (dir, file) = read_file(Path::new("app/Cargo.toml"), METADATA).map_err(debug)?;
        assert_eq!(dir, Path::new("app"));
        assert_eq!(file.dependencies.len(), 1);
        let doc = ConfigDocument::parse(Path::new("app/Cargo.toml"), METADATA)?;
        assert_eq!(doc.names(), ["local"]);
        assert_eq!(doc.output_of("local").as_deref(), Some("l.rs"));
        Ok(())
    }

    #[test]
    fn a_bad_key_in_the_metadata_points_into_the_cargo_toml() -> Outcome {
        let text = "[package]\nname = \"app\"\n\n[package.metadata.sofi]\nbogus = 1\n";
        let problems = read_file(Path::new("Cargo.toml"), text).err().ok_or("it was read")?;
        let source = problems.first().and_then(|problem| problem.source()).ok_or("no source")?;
        insta::assert_snapshot!(source.to_string());
        Ok(())
    }

    #[test]
    fn a_cargo_toml_that_is_not_toml_is_an_error_naming_it() {
        let broken = found("Cargo.toml", "[package\nname = \"app\"\n");
        assert_eq!(
            select_config_file(found("sofi.toml", "x"), broken)
                .err()
                .map(|error| error.to_string()),
            Some("Cargo.toml is not valid TOML".to_owned())
        );
    }

    const SOFI_TOML: &str = "# the libraries\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\nlit = { version = \"^3\", output = \"src/lit.rs\" }\n\n[pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\nkit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";

    const CARGO_TOML: &str = "# the crate\n[package]\nname = \"app\"  # kept\nversion = \"0.1.0\"\n\n[package.metadata.sofi.dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\nlit = { version = \"^3\", output = \"src/lit.rs\" }\n\n[package.metadata.sofi.pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\nkit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n\n[profile.release]\nlto = true\n";

    const CARGO_TOML_WITH_SIBLING_TABLE: &str = "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n\n[package.metadata.sofi.other]\nx = 1\n\n[profile.release]\nlto = true\n";

    type Operation = fn(ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>>;

    fn pins_of(pins: &[(&str, &str, &str)]) -> Result<Pins, Box<dyn Error>> {
        pins.iter()
            .map(|(name, version, integrity)| Ok((name.parse()?, pin(version, integrity)?)))
            .collect()
    }

    fn add(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        let edit = DependencyEdit {
            name: "@acme/ui-kit".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1.1.0".parse::<Range>()?)),
            kind: DependencyKind::Library { backend: Some(Backend::Maud), output: None },
        };
        let pins = pins_of(&[
            (
                "lit",
                "3.3.1",
                "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "kit",
                "1.0.0",
                "sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "@acme/ui-kit",
                "1.1.0",
                "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
        ])?;
        Ok(doc.with_dependency(&edit)?.with_pins(&pins))
    }

    fn remove(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        Ok(doc.without_dependency("local")?)
    }

    fn update(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        let pins = pins_of(&[
            (
                "lit",
                "3.4.0",
                "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "kit",
                "1.0.0",
                "sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
        ])?;
        Ok(doc.with_pins(&pins))
    }

    fn prune(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        Ok(doc.with_pins(&pins_of(&[("lit", "3.3.1", "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==")])?))
    }

    #[rstest]
    #[case::package("package = 1\n", "package")]
    #[case::metadata("[package]\nname = \"app\"\nmetadata = 1\n", "metadata")]
    #[case::sofi("[package.metadata]\nsofi = 1\n", "sofi")]
    fn a_value_on_the_way_to_the_metadata_table_is_named(
        #[case] text: &str,
        #[case] key: &'static str,
    ) -> Outcome {
        let path = Path::new("Cargo.toml");
        assert_eq!(
            ConfigDocument {
                doc: text.parse()?,
                pins: Pins::default(),
                path: path.to_path_buf(),
                location: ConfigLocation::CargoToml,
            }
            .root_mut()
            .err(),
            Some(ConfigError::MetadataNotATable { path: path.to_path_buf(), key })
        );
        Ok(())
    }

    #[rstest]
    #[case("sofi_toml_add", "sofi.toml", SOFI_TOML, add)]
    #[case("sofi_toml_remove", "sofi.toml", SOFI_TOML, remove)]
    #[case("sofi_toml_update", "sofi.toml", SOFI_TOML, update)]
    #[case("sofi_toml_prune", "sofi.toml", SOFI_TOML, prune)]
    #[case("cargo_toml_add", "Cargo.toml", CARGO_TOML, add)]
    #[case("cargo_toml_remove", "Cargo.toml", CARGO_TOML, remove)]
    #[case("cargo_toml_update", "Cargo.toml", CARGO_TOML, update)]
    #[case("cargo_toml_prune", "Cargo.toml", CARGO_TOML, prune)]
    #[case("cargo_toml_first_pins", "Cargo.toml", CARGO_TOML_WITH_SIBLING_TABLE, update)]
    fn a_command_edits_the_config_where_it_is_and_leaves_the_rest(
        #[case] name: &str,
        #[case] path: &str,
        #[case] text: &str,
        #[case] operation: Operation,
    ) -> Outcome {
        let doc = ConfigDocument::parse(Path::new(path), text)?;
        insta::assert_snapshot!(name, operation(doc)?.text());
        Ok(())
    }

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }
}
