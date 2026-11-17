//! The config file `sofi.toml` as text: the values it shares with the command
//! line, its `[dependencies]` and `[pins]` read from text, and edited as a
//! [`SofiTomlMut`] by the commands that write it. Reading and writing the file
//! are the binary's.
use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::{
    npmrc::Registries,
    package::{PackageName, ParseError, Pin, Pins, Range, RegistryUrl},
    resolve::{self, Requester, Requirement},
};

/// A rename rule written `FROM=TO`, as a command line or config value.
///
/// # Examples
///
/// ```
/// use sofi_core::config::RenameRule;
///
/// # fn main() -> Result<(), sofi_core::config::NotARule> {
/// let rule: RenameRule = "ui-*=x-*".parse()?;
/// assert_eq!((rule.from.as_str(), rule.to.as_str()), ("ui-*", "x-*"));
/// assert!("ui-*".parse::<RenameRule>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct RenameRule {
    /// The pattern of the tags to rename.
    pub from: String,
    /// The pattern of the new tags.
    pub to: String,
}

/// A rename rule written without `=`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{text} is not FROM=TO")]
pub struct NotARule {
    /// The rule as written.
    text: String,
}

impl core::str::FromStr for RenameRule {
    type Err = NotARule;

    fn from_str(rule: &str) -> Result<Self, NotARule> {
        rule.split_once('=')
            .map(|(from, to)| Self { from: from.to_owned(), to: to.to_owned() })
            .ok_or_else(|| NotARule { text: rule.to_owned() })
    }
}

impl TryFrom<String> for RenameRule {
    type Error = NotARule;

    fn try_from(rule: String) -> Result<Self, NotARule> {
        rule.parse()
    }
}

/// The backend of the generated code, as a command line or config value.
///
/// # Examples
///
/// ```
/// use sofi_core::config::Backend;
///
/// assert_eq!(Backend::default(), Backend::Html);
/// assert_eq!(Backend::Maud.name(), "maud");
/// ```
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Plain markup strings.
    #[default]
    Html,
    /// `maud::Render` impls.
    Maud,
    /// A component per element.
    Dioxus,
    /// A module of leptos components.
    Leptos,
}

impl Backend {
    /// The name of the port of this choice, which is also its `--backend`
    /// value.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Maud => "maud",
            Self::Dioxus => "dioxus",
            Self::Leptos => "leptos",
        }
    }
}

/// How the generated module is laid out: the `--layout` value.
///
/// # Examples
///
/// ```
/// use sofi_core::config::Layout;
///
/// assert_eq!(Layout::default(), Layout::File);
/// assert_eq!(Layout::Features.name(), "features");
/// ```
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// A file per manifest.
    #[default]
    File,
    /// A directory with `mod.rs` and a file per element.
    Modules,
    /// As `modules`, each element module behind the cargo feature named after
    /// its tag.
    Features,
}

impl Layout {
    /// The `--layout` value of this layout.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Modules => "modules",
            Self::Features => "features",
        }
    }
}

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
/// assert_eq!(sofi_core::config::default_output("@acme/ui-kit"), "src/ui_kit.rs");
/// ```
#[must_use]
pub fn default_output(name: &str) -> String {
    format!("src/{}.rs", rust_name(name.rsplit('/').next().unwrap_or(name)))
}

const DEPENDENCIES: &str = "dependencies";
const PINS: &str = "pins";
const VERSION: &str = "version";
const PATH: &str = "path";
const OUTPUT: &str = "output";
const BACKEND: &str = "backend";
const INTEGRITY: &str = "integrity";

/// One `[dependencies]` entry of the config file as written.
#[derive(Debug)]
pub enum Dependency {
    /// A library with a Custom Elements Manifest, whose code `sofi gen` writes
    /// to its `output`.
    Library(Library),
    /// A package without one (htmx, Alpine): pinned and vendored, no code. It
    /// is a root of the resolution with the range it is written with.
    Script(Range),
}

impl Dependency {
    /// The library, unless it is a script.
    #[must_use]
    pub fn into_library(self) -> Option<Library> {
        match self {
            Self::Library(library) => Some(library),
            Self::Script(_) => None,
        }
    }
}

/// A [`Dependency`] that has an `output`.
#[derive(Debug)]
pub struct Library {
    /// Where its library comes from.
    pub source: Source,
    /// A `.rs` file, or a directory.
    pub output: PathBuf,
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    pub backend: Backend,
    /// How the module is laid out.
    pub layout: Layout,
    /// Globs of the tags to keep.
    pub only: Vec<String>,
    /// Globs of the tags to drop.
    pub except: Vec<String>,
    /// Rules that rename tags.
    pub rename: Vec<RenameRule>,
}

/// The keys of an entry written as a table, all optional.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawDependency {
    path: Option<String>,
    version: Option<String>,
    output: Option<PathBuf>,
    types: Option<PathBuf>,
    backend: Option<Backend>,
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
    type Error = Error;

    fn try_from(raw: RawDependency) -> Result<Self, Self::Error> {
        let script = raw.is_script();
        let source = Source::read(raw.path, raw.version.as_deref())?;
        match raw.output {
            Some(output) => Ok(Self::Library(Library {
                source,
                output,
                types: raw.types,
                backend: raw.backend.unwrap_or_default(),
                layout: raw.layout.unwrap_or_default(),
                only: raw.only,
                except: raw.except,
                rename: raw.rename,
            })),
            None => match (script, source) {
                (true, Source::Registry(range)) => Ok(Self::Script(range)),
                (true, Source::Path(_)) | (false, _) => Err(Error::NoOutput),
            },
        }
    }
}

/// Reads an entry written as a range or as a table.
struct Reader;

impl<'de> serde::de::Visitor<'de> for Reader {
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
struct Written(RawDependency);

impl<'de> serde::Deserialize<'de> for Written {
    /// A string is the range of a script dependency; a table has the keys of
    /// [`RawDependency`].
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Reader).map(Self)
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
    #[error("{} has no [dependencies] table", path.display())]
    #[diagnostic(help("run sofi add <package> to add a library"))]
    NoDependencies {
        /// The config file.
        path: PathBuf,
    },
    /// The `version` of a registry dependency is not an npm range.
    #[error(transparent)]
    Range(#[from] ParseError),
    /// A table without `output` asks for code or holds more than a `version`.
    #[error("it has no output")]
    #[diagnostic(help("set output to generate code, or keep only version to pin a script"))]
    NoOutput,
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
    #[error("[dependencies] of the config file is not a table")]
    DependenciesNotATable,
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
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenFile {
    // Absent is told apart from empty, for a clearer error.
    dependencies: Option<BTreeMap<String, Written>>,
    #[serde(default)]
    pins: Pins,
}

/// The config file, every entry checked.
#[derive(Debug)]
pub struct SofiToml {
    /// The entries by key.
    pub dependencies: BTreeMap<PackageName, Dependency>,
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
pub fn read_file(path: &Path, text: &str) -> Result<(PathBuf, SofiToml), Vec<Problem>> {
    let written: WrittenFile = toml::from_str(text).map_err(|source| {
        vec![Problem::File(Error::Toml { path: path.to_path_buf(), source: Box::new(source) })]
    })?;
    let WrittenFile { dependencies, pins } = written;
    let dependencies = dependencies
        .ok_or_else(|| vec![Problem::File(Error::NoDependencies { path: path.to_path_buf() })])?;
    let dependencies =
        together(dependencies.into_iter().map(|(name, Written(raw))| checked(path, &name, raw)))?;
    let file = SofiToml { dependencies: dependencies.into_iter().collect(), pins };
    Ok((path.parent().map(Path::to_path_buf).unwrap_or_default(), file))
}

/// The entry `name` of the config file `path` written as `raw`, checked.
fn checked(
    path: &Path,
    key: &str,
    raw: RawDependency,
) -> Result<(PackageName, Dependency), Vec<Problem>> {
    let entry =
        |cause| vec![Problem::Entry { path: path.to_path_buf(), name: key.to_owned(), cause }];
    let name = key.parse::<PackageName>().map_err(|cause| entry(Error::from(cause)))?;
    Dependency::try_from(raw).map(|dependency| (name, dependency)).map_err(entry)
}

/// The values of `results`, or every problem of the failed ones.
///
/// # Errors
///
/// The problems of all the failed results, in order.
///
/// # Examples
///
/// ```
/// use sofi_core::config::together;
///
/// let all = [Ok(1), Err(vec!["a"]), Err(vec!["b"])];
/// assert_eq!(together(all.into_iter()), Err(vec!["a", "b"]));
/// ```
pub fn together<T, E>(results: impl Iterator<Item = Result<T, Vec<E>>>) -> Result<Vec<T>, Vec<E>> {
    let (found, failed): (Vec<_>, Vec<_>) = results.partition(Result::is_ok);
    let problems: Vec<E> = failed.into_iter().filter_map(Result::err).flatten().collect();
    if problems.is_empty() {
        Ok(found.into_iter().filter_map(Result::ok).collect())
    } else {
        Err(problems)
    }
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
        .filter_map(|(name, dependency)| Some((name, dependency.into_library()?)))
        .filter_map(|(name, library)| match library.source {
            Source::Path(library) => Some((name, dir.join(library))),
            Source::Registry(_) => None,
        })
        .collect();
    Ok(FetchEntries { libraries, pins: file.pins })
}

/// The path dependencies, by key and library directory, and the pins of a
/// config file.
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
    /// Each path dependency: its key and library directory.
    pub libraries: Vec<(PackageName, PathBuf)>,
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
    preferences: resolve::Preferences,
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
        Self { dir, requirements: Vec::new(), preferences: BTreeMap::new(), registries }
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
        let preferences = file.pins.versions();
        Ok(Self { dir, requirements, preferences, registries })
    }

    /// The same config with `scope` sent to `registry` as well: all a pure
    /// step may change of what `.npmrc` answered. It adds or moves one scope;
    /// it cannot drop a registry or touch a token.
    pub fn scoped(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { registries: self.registries.scoped(scope, registry), ..self }
    }

    /// The registries and tokens of the `.npmrc` beside the config file.
    #[must_use]
    #[expect(clippy::same_name_method, reason = "the inherent borrows what the trait copies")]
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
    #[expect(clippy::same_name_method, reason = "the inherent borrows what the trait copies")]
    pub fn requirements(&self) -> &[(PackageName, Requirement)] {
        &self.requirements
    }

    /// The versions the file pins.
    #[must_use]
    pub const fn pins(&self) -> &resolve::Preferences {
        &self.preferences
    }
}

/// The entry of a library that comes from a registry: its key and range.
fn registry_entry((key, dependency): (PackageName, Dependency)) -> Option<(PackageName, Range)> {
    match dependency {
        Dependency::Library(Library { source: Source::Registry(range), .. })
        | Dependency::Script(range) => Some((key, range)),
        Dependency::Library(Library { source: Source::Path(_), .. }) => None,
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
pub enum Kind {
    /// Code is generated: the `backend` and `output` when given; a new entry
    /// gets the default output.
    Library {
        /// The backend to write, when given.
        backend: Option<Backend>,
        /// The output to write, when given.
        output: Option<String>,
    },
    /// A script to vendor: written as a bare range, without `output`.
    Script,
}

/// One `[dependencies]` entry to write: its source and what it is for.
#[derive(Debug, Clone)]
pub struct Edit {
    /// The dependency key.
    pub name: PackageName,
    /// What the entry does with its source.
    pub source: SourceEdit,
    /// What the entry is for.
    pub kind: Kind,
}

/// The config file as written, comments and layout kept, for the commands
/// that edit it; it reads the same keys as [`SofiToml`].
#[derive(Debug, Clone)]
pub struct SofiTomlMut {
    doc: DocumentMut,
    pins: Pins,
    /// The config file, to name in the problems of its entries.
    path: PathBuf,
}

/// The `[pins]` of a config file alone.
#[derive(serde::Deserialize)]
struct PinsOnly {
    #[serde(default)]
    pins: Pins,
}

impl SofiTomlMut {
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
    /// use sofi_core::config::SofiTomlMut;
    ///
    /// # fn main() -> Result<(), sofi_core::config::Error> {
    /// let doc = SofiTomlMut::parse(Path::new("sofi.toml"), "# c\n[dependencies]\n")?;
    /// assert_eq!(doc.text(), "# c\n[dependencies]\n");
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(path: &Path, text: &str) -> Result<Self, Error> {
        let doc: DocumentMut = text.parse().map_err(|source| Error::TomlEdit {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
        let PinsOnly { pins } = toml::from_str(text)
            .map_err(|source| Error::Toml { path: path.to_path_buf(), source: Box::new(source) })?;
        Ok(Self { doc, pins, path: path.to_path_buf() })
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
        let entry = self.doc.get(DEPENDENCIES)?.as_table_like()?.get(name)?.as_table_like()?;
        Some(entry.get(OUTPUT)?.as_str()?.to_owned())
    }

    /// The doc with the entry `edit` describes, created when missing.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is not a table.
    pub fn with_dependency(mut self, edit: &Edit) -> Result<Self, Error> {
        let entries = self
            .doc
            .entry(DEPENDENCIES)
            .or_insert(toml_edit::table())
            .as_table_like_mut()
            .ok_or(Error::DependenciesNotATable)?;
        edit_entries(entries, edit)?;
        Ok(self)
    }

    /// The doc without the entry `name`.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is missing or not a table.
    pub fn without_dependency(mut self, name: &str) -> Result<Self, Error> {
        let entries = self
            .doc
            .get_mut(DEPENDENCIES)
            .and_then(Item::as_table_like_mut)
            .ok_or(Error::DependenciesNotATable)?;
        drop(entries.remove(name));
        Ok(self)
    }

    /// The doc with its `[pins]` replaced by `pins`; no pins add no table.
    #[must_use]
    pub fn with_pins(mut self, pins: &Pins) -> Self {
        let table: Table = pins.iter().map(|(name, pin)| (name.as_str(), pin_item(pin))).collect();
        let untouched = pins.is_empty() && self.doc.get(PINS).is_none();
        drop((!untouched).then(|| self.doc.insert(PINS, Item::Table(table))));
        self.pins = pins.clone();
        self
    }

    /// The text of the doc, with the comments and layout it was read with.
    #[must_use]
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The `(key, item)` pairs of the table `key`, none when it is missing.
    fn entries(&self, key: &'static str) -> impl Iterator<Item = (&str, &Item)> {
        self.doc.get(key).and_then(Item::as_table_like).into_iter().flat_map(TableLike::iter)
    }
}

/// Writes `edit` into the `[dependencies]` table `entries`.
fn edit_entries(entries: &mut dyn TableLike, edit: &Edit) -> Result<(), Error> {
    let state = entries.get(edit.name.as_str()).map(Entry::of).unwrap_or(Entry::Missing);
    if let Some(range) = bare_range(edit, &state) {
        drop(entries.insert(edit.name.as_str(), value(range)));
        return Ok(());
    }
    // A bare range has no output yet, as a new entry has none.
    let fresh = !matches!(state, Entry::Table);
    if let Entry::Bare(range) = state {
        let table: InlineTable = [(VERSION, range)].into_iter().collect();
        drop(entries.insert(edit.name.as_str(), Item::Value(Value::InlineTable(table))));
    }
    let entry = entries
        .entry(edit.name.as_str())
        .or_insert(Item::Value(Value::InlineTable(InlineTable::new())))
        .as_table_like_mut()
        .ok_or(Error::DependenciesNotATable)?;
    edited(entry, edit, fresh);
    Ok(())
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
fn bare_range(edit: &Edit, state: &Entry) -> Option<String> {
    match (&edit.kind, &edit.source, state) {
        (
            Kind::Script,
            SourceEdit::Set(Source::Registry(range)),
            Entry::Missing | Entry::Bare(_),
        ) => Some(range.to_string()),
        (Kind::Script, SourceEdit::Set(_) | SourceEdit::Keep, Entry::Bare(range)) => {
            Some(range.clone())
        }
        (Kind::Library { .. }, ..) | (Kind::Script, _, Entry::Missing | Entry::Table) => None,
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

/// `pin` as an inline table.
fn pin_item(pin: &Pin) -> Item {
    let fields = [(VERSION, pin.version.to_string()), (INTEGRITY, pin.integrity.to_string())];
    Item::Value(Value::InlineTable(fields.into_iter().collect()))
}

/// Writes `edit` into its `entry`; a `fresh` one also gets the default output.
fn edited(entry: &mut dyn TableLike, edit: &Edit, fresh: bool) {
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
    let Kind::Library { backend, output } = &edit.kind else { return };
    if let Some(backend) = backend {
        set(entry, BACKEND, backend.name());
    }
    if let Some(output) =
        output.clone().or_else(|| fresh.then(|| default_output(edit.name.as_str())))
    {
        set(entry, OUTPUT, &output);
    }
}

fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    drop(table.insert(key, value(text)));
}

#[cfg(test)]
mod tests {
    use core::{error::Error, fmt::Debug};

    use super::{
        super::package::{Integrity, Version},
        Error as ConfigError, *,
    };

    type Outcome = Result<(), Box<dyn Error>>;

    /// The pin of `version` with `integrity`.
    fn pin(version: &str, integrity: &str) -> Result<Pin, Box<dyn Error>> {
        Ok(Pin { version: Version::parse(version)?, integrity: integrity.parse::<Integrity>()? })
    }

    /// `@acme/ui-kit@^1.1.0` added with maud to a doc with one path entry,
    /// and lit pinned.
    fn edited() -> Result<(SofiTomlMut, Pins), Box<dyn Error>> {
        let doc = SofiTomlMut::parse(
            Path::new("sofi.toml"),
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n",
        )?;
        let edit = Edit {
            name: "@acme/ui-kit".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1.1.0".parse::<Range>()?)),
            kind: Kind::Library { backend: Some(Backend::Maud), output: None },
        };
        let pins = Pins::from_iter([("lit".parse::<PackageName>()?, pin("3.3.1", "sha512-eA==")?)]);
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

    #[test]
    fn a_new_entry_and_the_pins_are_written_as_inline_tables() -> Outcome {
        assert_eq!(
            edited()?.0.text(),
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n\"@acme/ui-kit\" = { version = \"^1.1.0\", backend = \"maud\", output = \"src/ui_kit.rs\" }\n\n[pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-eA==\" }\n"
        );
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
            .and_then(|(_, dependency)| dependency.into_library())
            .ok_or("no library entry")?;
        assert_eq!(file.pins, pins);
        assert_eq!(doc.pins(), pins);
        assert_eq!(ui_kit.source, Source::Registry("^1.1.0".parse::<Range>()?));
        assert_eq!(ui_kit.backend, Backend::Maud);
        assert_eq!(ui_kit.output, Path::new("src/ui_kit.rs"));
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
        assert_eq!(SofiTomlMut::parse(config, text)?.dependencies().err(), Some(vec![entry]));
        Ok(())
    }

    #[test]
    fn a_version_that_is_not_a_string_is_reported_as_one() -> Outcome {
        doc_reader_gives(
            "[dependencies]\nboth = { version = 1, output = \"o.rs\" }\n",
            ConfigError::NotAString { key: VERSION },
        )
    }

    #[test]
    fn a_path_that_is_not_a_string_is_reported_as_one() -> Outcome {
        doc_reader_gives(
            "[dependencies]\nboth = { path = 1, output = \"o.rs\" }\n",
            ConfigError::NotAString { key: PATH },
        )
    }

    #[test]
    fn a_registry_source_replaces_the_path_of_an_entry() -> Outcome {
        let doc = SofiTomlMut::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nlocal = { path = \"../l\", output = \"l.rs\" }\n",
        )?;
        let edit = Edit {
            name: "local".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1".parse::<Range>()?)),
            kind: Kind::Library { backend: None, output: None },
        };
        let text = doc.with_dependency(&edit)?.text();
        assert_eq!(text, "[dependencies]\nlocal = { output = \"l.rs\" , version = \"^1\" }\n");
        assert_eq!(
            SofiTomlMut::parse(Path::new("sofi.toml"), &text)?.dependencies().map_err(debug)?,
            [("local".to_owned(), Source::Registry("^1".parse::<Range>()?))]
        );
        Ok(())
    }

    /// The edit that adds the script `name` at `range`.
    fn script(name: &str, range: &str) -> Result<Edit, ParseError> {
        let name = name.parse::<PackageName>()?;
        range.parse::<Range>().map(|range| Edit {
            name,
            source: SourceEdit::Set(Source::Registry(range)),
            kind: Kind::Script,
        })
    }

    #[test]
    fn a_script_dependency_is_a_bare_range_that_gen_skips() -> Outcome {
        // given a script added to a doc, once fresh and once over a table
        let doc = SofiTomlMut::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nhtmx = { version = \"^1\" }\n",
        )?;
        let text = doc
            .with_dependency(&script("htmx.org", "^2.0.0")?)?
            .with_dependency(&script("alpinejs", "^3.0.0")?)?
            .text();

        // then it is written bare and read back as a range
        assert_eq!(
            text,
            "[dependencies]\nhtmx = { version = \"^1\" }\n\"htmx.org\" = \"^2.0.0\"\nalpinejs = \"^3.0.0\"\n"
        );
        let read_back = SofiTomlMut::parse(Path::new("sofi.toml"), &text)?;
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
        let doc = SofiTomlMut::parse(Path::new("sofi.toml"), "[dependencies]\nlit = \"^3\"\n")?;
        let edit = Edit {
            name: "lit".parse::<PackageName>()?,
            source: SourceEdit::Keep,
            kind: Kind::Library { backend: None, output: None },
        };
        assert_eq!(
            doc.with_dependency(&edit)?.text(),
            "[dependencies]\nlit = { version = \"^3\", output = \"src/lit.rs\" }\n"
        );
        Ok(())
    }

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }
}
