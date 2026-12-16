//! The config file `sofi.toml` as text: the values it shares with the command
//! line, its `[dependencies]` and `[pins]` read from text, and edited as a
//! [`ConfigDocument`] by the commands that write it. Reading and writing the file
//! are the binary's. The same keys may sit in the `[package.metadata.sofi]`
//! table of a `Cargo.toml`.
use alloc::collections::{BTreeMap, btree_map};
mod registry_edit;
mod vendor;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};
pub(crate) use vendor::Bundles;
pub use vendor::{AssetPath, AssetPathError, Assets};

use sofi_types::{
    cargo_toml::CargoToml,
    import_base::{ImportBase, ImportBaseProblem},
    validated::{NonEmptyVec, Validated, collect_validated, zip_validated},
};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::{
    codegen::{Backend, CodegenSettings, Layout, Loader, RenameRule, TagGlob},
    file::{self, File},
    integrity::Integrity,
    npmrc::{Registries, Routes},
    package_name::{PackageName, PackageScope},
    pin::{Pin, Pins},
    range::{ParseError, Range, Version},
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
    const RESERVED: &[&str] = &[
        "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
        "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
        "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub",
        "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type",
        "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
    ];
    let module: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect();
    if module.is_empty() {
        return "__".to_owned();
    }
    if matches!(module.as_str(), "_" | "lib" | "main")
        || module.starts_with(|c: char| c.is_ascii_digit())
        || RESERVED.contains(&module.as_str())
    {
        format!("_{module}")
    } else {
        module
    }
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
const VENDOR: &str = "vendor";
const VERSION: &str = "version";
const PATH: &str = "path";
const REGISTRY: &str = "registry";
const OUTPUT: &str = "output";
const BACKEND: &str = "backend";
const INTEGRITY: &str = "integrity";

/// The `[vendor]` table of `sofi.toml` or `[package.metadata.sofi.vendor]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorConfig {
    /// Directory where vendored files and bundles are written.
    pub dir: PathBuf,
    /// URL prefix for serving vendored files (default `/vendor`).
    pub url_prefix: Option<ImportBase>,
    /// Tree-shake generated Rust and vendored JS to components used in project sources.
    pub used: bool,
    /// Bundle and minify reachable ESM modules into a content-hashed file.
    pub bundle: bool,
    /// Optional relative directories or glob patterns scanned for `--used` components.
    pub scan: Vec<String>,
}

/// Codegen options allowed on a `[dependencies]` entry without `output` (for `--build-rs` and `sofi lint`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LibraryOptions {
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    pub backend: Option<Backend>,
    /// Globs of the tags to keep.
    pub only: Vec<TagGlob>,
    /// Globs of the tags to drop.
    pub except: Vec<TagGlob>,
    /// Rules that rename tags, the first match wins.
    pub rename: Vec<RenameRule>,
    /// Literal tag prefix to omit from generated Rust names.
    pub strip_prefix: Option<String>,
    /// Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`).
    pub meta: bool,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union enums.
    pub serde: bool,
    /// CSS files whose `--*` custom properties become `pub mod tokens` constants.
    pub tokens: Vec<PathBuf>,
}

impl LibraryOptions {
    /// Returns `true` when no codegen option was configured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.types.is_none()
            && self.backend.is_none()
            && self.only.is_empty()
            && self.except.is_empty()
            && self.rename.is_empty()
            && self.strip_prefix.is_none()
            && !self.meta
            && !self.serde
            && self.tokens.is_empty()
    }
}

/// One `[dependencies]` entry of the config file as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dependency {
    /// A library with a Custom Elements Manifest, whose code `sofi gen` writes
    /// to its `output`.
    WithOutput(LibraryGeneration),
    /// An entry `sofi gen` writes no code for: a package without a manifest
    /// (htmx, Alpine), or a library whose code the build script generates; it
    /// has no `output`. It is pinned and vendored, and a registry one is a
    /// root of the resolution with the range it is written with.
    WithoutOutput(Source, LibraryOptions),
}

impl Dependency {
    /// Returns the generation settings and source of an entry with a configured output.
    #[must_use]
    pub fn into_generation(self) -> Option<LibraryGeneration> {
        match self {
            Self::WithOutput(library) => Some(library),
            Self::WithoutOutput(..) => None,
        }
    }

    /// Where the entry takes its package from.
    #[must_use]
    pub fn into_source(self) -> Source {
        match self {
            Self::WithOutput(library) => library.source,
            Self::WithoutOutput(source, _) => source,
        }
    }
}

/// A [`Dependency`] that has an `output`.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    registry: Option<String>,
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
    meta: Option<bool>,
    serde: Option<bool>,
    tokens: Vec<PathBuf>,
    used: Option<bool>,
    #[serde(rename = "import-base")]
    import_base: Option<String>,
}

impl RawDependency {
    /// The first key that only means something with an `output`.
    fn output_only_key(&self) -> Option<&'static str> {
        [
            ("layout", self.layout.is_some()),
            ("loader", self.loader.is_some() && self.bundle.is_none()),
            ("used", self.used.is_some()),
            ("import-base", self.import_base.is_some()),
        ]
        .into_iter()
        .find_map(|(key, given)| given.then_some(key))
    }

    fn into_checked_entry(self, key: &str) -> Validated<CheckedEntry, Error> {
        let name =
            key.parse::<PackageName>().map_err(|cause| NonEmptyVec::from(Error::from(cause)));
        let output_only_key = self.output_only_key();
        let has_version = self.version.is_some();
        let source = Source::read(self.path, self.version.as_deref()).map_err(NonEmptyVec::from);
        let registry =
            parse_entry_registry(name.as_ref().ok(), has_version, self.registry.as_deref());
        let delivery = parse_delivery(self.bundle, self.loader, self.assets);
        let import_base = self
            .import_base
            .as_deref()
            .map(str::parse::<ImportBase>)
            .transpose()
            .map_err(|cause| NonEmptyVec::from(Error::from(cause)));
        let settings = match self.output {
            Some(output) => Ok(ParsedSettings::WithOutput(CodegenSettings {
                output,
                types: self.types,
                backend: self.backend.unwrap_or_default(),
                layout: self.layout.unwrap_or_default(),
                loader: self.loader.unwrap_or_default(),
                only: self.only,
                except: self.except,
                rename: self.rename,
                strip_prefix: self.strip_prefix,
                meta: self.meta.unwrap_or(false),
                serde: self.serde.unwrap_or(false),
                tokens: self.tokens,
                used: self.used.unwrap_or(false),
                import_base: None,
            })),
            None => missing_output_settings(
                output_only_key,
                LibraryOptions {
                    types: self.types,
                    backend: self.backend,
                    only: self.only,
                    except: self.except,
                    rename: self.rename,
                    strip_prefix: self.strip_prefix,
                    meta: self.meta.unwrap_or(false),
                    serde: self.serde.unwrap_or(false),
                    tokens: self.tokens,
                },
            ),
        };
        let (((((name, source), settings), delivery), registry), import_base) = zip_validated(
            zip_validated(
                zip_validated(zip_validated(zip_validated(name, source), settings), delivery),
                registry,
            ),
            import_base,
        )?;
        let dependency = match settings {
            ParsedSettings::WithOutput(settings) => Dependency::WithOutput(LibraryGeneration {
                source,
                settings: CodegenSettings { import_base, ..settings },
            }),
            ParsedSettings::WithoutOutput(options) => Dependency::WithoutOutput(source, options),
        };
        Ok(CheckedEntry { name, dependency, delivery, registry })
    }
}

enum ParsedSettings {
    WithOutput(CodegenSettings),
    WithoutOutput(LibraryOptions),
}

fn missing_output_settings(
    output_only_key: Option<&'static str>,
    options: LibraryOptions,
) -> Validated<ParsedSettings, Error> {
    output_only_key
        .map(|key| Err(NonEmptyVec::from(Error::KeyWithoutOutput { key })))
        .unwrap_or(Ok(ParsedSettings::WithoutOutput(options)))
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
        source: Box<toml_edit::de::Error>,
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
    /// The `[vendor]` directory is empty.
    #[error("[vendor] dir is empty")]
    #[diagnostic(help("set dir to a directory such as \"public/vendor\""))]
    EmptyVendorDir,
    /// The `[vendor]` directory to write is not UTF-8, so TOML cannot hold it.
    #[error("the vendor directory {} is not UTF-8", path.display())]
    VendorDirNotUtf8 {
        /// The directory.
        path: PathBuf,
    },
    /// `[vendor]` is a value, so keys cannot be written into it.
    #[error("[vendor] of {} is not a table", path.display())]
    VendorNotATable {
        /// The config file.
        path: PathBuf,
    },
    /// A `[vendor]` `scan` pattern is empty or absolute.
    #[error("[vendor] scan entry {pattern:?} must be a non-empty relative path or glob")]
    InvalidVendorScan {
        /// The invalid pattern.
        pattern: String,
    },
    /// An `import-base` or `[vendor] url-prefix` is invalid.
    #[error(transparent)]
    ImportBase(#[from] ImportBaseProblem),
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
    /// Only scoped npm dependencies may set a registry.
    #[error("registry requires a scoped npm package and a version")]
    RegistryWithoutScope,
    /// A registry address is not a valid npm registry URL.
    #[error("registry is not an npm registry URL")]
    RegistryUrl(#[source] ParseError),
    /// Two declarations route one scope to different registries.
    #[error("conflicting registry URLs for {scope}")]
    #[diagnostic(help("use one registry URL for all packages in {scope}"))]
    RegistryConflict {
        /// The npm scope.
        scope: String,
    },
    /// A named registry refers to a value that is not an npm scope.
    #[error("registry {name} has an invalid npm scope {scope:?}")]
    #[diagnostic(help("use scopes like @acme, without a package name"))]
    RegistryScope {
        /// The registry name in the config.
        name: String,
        /// The invalid scope as written.
        scope: String,
    },
    /// An argument to the scope setter is not a package scope.
    #[error("invalid npm scope")]
    #[diagnostic(help("use a scope like @acme, without a package name"))]
    InvalidPackageScope,
    /// Two named declarations disagree about TLS at the same endpoint.
    #[error("registry {name} has conflicting strict-ssl settings for {}", url.as_str())]
    #[diagnostic(help("use one strict-ssl setting for each registry URL"))]
    RegistryTlsConflict {
        /// The registry name in the config.
        name: String,
        /// The validated URL of the registry.
        url: RegistryUrl,
    },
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
    /// Of one dependency or named registry entry.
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
    registry: Option<String>,
    #[serde(default)]
    registries: BTreeMap<String, RawRegistry>,
    vendor: Option<RawVendor>,
    #[serde(default)]
    build: BuildConfig,
    // Absent is told apart from empty, for a clearer error.
    dependencies: Option<BTreeMap<String, DependencyEntry>>,
    #[serde(default)]
    pins: Pins,
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawVendor {
    dir: PathBuf,
    url_prefix: Option<String>,
    #[serde(default)]
    used: bool,
    #[serde(default)]
    bundle: bool,
    #[serde(default)]
    scan: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawRegistry {
    url: String,
    #[serde(default)]
    scopes: Vec<String>,
    strict_ssl: Option<bool>,
}

struct NamedRegistry {
    name: String,
    url: RegistryUrl,
    scopes: Vec<PackageScope>,
    strict_ssl: bool,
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

    fn settings_path(self) -> &'static [&'static str] {
        match self {
            Self::SofiToml => &[],
            Self::CargoToml => &["package", "metadata", "sofi"],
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
) -> Result<Option<T>, toml_edit::de::Error> {
    deserialize_table(ConfigLocation::of(path), toml_edit::de::Deserializer::parse(text)?)
}

fn deserialize_table<T: serde::de::DeserializeOwned>(
    location: ConfigLocation,
    source: toml_edit::de::Deserializer<impl AsRef<str>>,
) -> Result<Option<T>, toml_edit::de::Error> {
    match location {
        ConfigLocation::SofiToml => T::deserialize(source).map(Some),
        ConfigLocation::CargoToml => {
            serde::Deserialize::deserialize(source).map(CargoToml::into_table)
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

/// Build-script output settings. `module` defaults to `ui.rs`.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildConfig {
    /// Filename included from `OUT_DIR`.
    pub module: Option<String>,
    /// Backend for libraries without an explicit codegen output.
    pub backend: Option<Backend>,
}

/// The config file, every entry checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigEntries {
    /// Build-script settings.
    pub build: BuildConfig,
    pub(crate) bundles: Bundles,
    routes: Routes,
    /// Optional `[vendor]` settings.
    pub vendor: Option<VendorConfig>,
    /// The entries by key.
    pub dependencies: BTreeMap<PackageName, Dependency>,
    /// The `assets` of the entries that list some.
    pub assets: Assets,
    /// The `[pins]`.
    pub pins: Pins,
}

impl ConfigEntries {
    /// Returns the configured prebuilt browser bundle within a package.
    #[must_use]
    pub fn bundle_file(&self, name: &PackageName) -> Option<&Path> {
        self.bundles.files.get(name).map(AssetPath::as_path)
    }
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
    validate_file(path, table(path, text)).map_err(NonEmptyVec::into_vec)
}

fn validate_file(
    path: &Path,
    parsed: Result<Option<RawConfig>, toml_edit::de::Error>,
) -> Validated<(PathBuf, ConfigEntries), Problem> {
    let raw_config = parsed.map_err(|source| {
        NonEmptyVec::from(Problem::File(Error::Toml {
            path: path.to_path_buf(),
            source: Box::new(source),
        }))
    })?;
    let RawConfig { registry, registries, vendor, build, dependencies: raw_deps, pins } =
        raw_config.unwrap_or_default();
    let vendor = parse_vendor(vendor);
    let raw_deps = raw_deps
        .or_else(|| {
            (registry.is_some()
                || !registries.is_empty()
                || vendor.as_ref().is_ok_and(Option::is_some))
            .then(BTreeMap::new)
        })
        .ok_or_else(|| {
            NonEmptyVec::from(Problem::File(Error::NoDependencies { path: path.to_path_buf() }))
        })?;
    let parsed_entries = collect_validated(
        raw_deps.into_iter().map(|(name, DependencyEntry(raw))| parse_dependency(path, &name, raw)),
    );
    let default = registry
        .as_deref()
        .map(RegistryUrl::try_from)
        .transpose()
        .map_err(|error| NonEmptyVec::from(Problem::File(Error::RegistryUrl(error))));
    let parsed_named = collect_validated(
        registries.into_iter().map(|(name, raw)| parse_named_registry(name, raw)),
    );
    let named_with_tls = parsed_named
        .and_then(|named| tls_policies_by_url(&named).map(|strict_ssl| (named, strict_ssl)));
    let entries_and_routes = zip_validated(parsed_entries, named_with_tls).and_then(
        |(checked_entries, (named, strict_ssl))| {
            scope_routes(path, &checked_entries, &named)
                .map(|scopes| (checked_entries, scopes, strict_ssl))
        },
    );
    let ((default, vendor), (checked_entries, scopes, strict_ssl)) =
        zip_validated(zip_validated(default, vendor), entries_and_routes)?;
    let routes = Routes { default, scopes, strict_ssl };
    let (dependencies, assets, bundles) = checked_entries
        .into_iter()
        .fold((BTreeMap::new(), Assets::new(), Bundles::default()), collect_checked_entry);
    let file = ConfigEntries { build, bundles, routes, vendor, dependencies, assets, pins };
    Ok((path.parent().map(Path::to_path_buf).unwrap_or_default(), file))
}

fn parse_vendor(raw: Option<RawVendor>) -> Validated<Option<VendorConfig>, Problem> {
    let Some(RawVendor { dir, url_prefix, used, bundle, scan }) = raw else {
        return Ok(None);
    };
    let dir_ok = dir
        .to_str()
        .map(|s| !s.trim().is_empty())
        .unwrap_or_else(|| !dir.as_os_str().is_empty())
        .then_some(dir)
        .ok_or_else(|| NonEmptyVec::from(Problem::File(Error::EmptyVendorDir)));
    let prefix_ok = url_prefix
        .as_deref()
        .map(str::parse::<ImportBase>)
        .transpose()
        .map_err(|err| NonEmptyVec::from(Problem::File(Error::from(err))));
    let scan_ok = validate_vendor_scan(scan);
    let ((validated_dir, validated_prefix), validated_scan) =
        zip_validated(zip_validated(dir_ok, prefix_ok), scan_ok)?;
    Ok(Some(VendorConfig {
        dir: validated_dir,
        url_prefix: validated_prefix,
        used,
        bundle,
        scan: validated_scan,
    }))
}

fn validate_vendor_scan(patterns: Vec<String>) -> Validated<Vec<String>, Problem> {
    collect_validated(patterns.into_iter().map(|pattern| {
        let valid = !pattern.trim().is_empty()
            && !pattern.starts_with(['/', '\\'])
            && !Path::new(&pattern).is_absolute();
        valid
            .then_some(pattern.clone())
            .ok_or_else(|| NonEmptyVec::from(Problem::File(Error::InvalidVendorScan { pattern })))
    }))
}

#[expect(
    clippy::disallowed_methods,
    reason = "single-pass fold populates disjoint maps from owned entries without cloning payloads"
)]
fn collect_checked_entry(
    (mut dependencies, mut assets, mut bundles): (
        BTreeMap<PackageName, Dependency>,
        Assets,
        Bundles,
    ),
    entry: CheckedEntry,
) -> (BTreeMap<PackageName, Dependency>, Assets, Bundles) {
    let name = entry.name;
    bundles.roots.insert(name.clone());
    let (entry_assets, bundle) = match entry.delivery {
        PackageDelivery::Standard { assets: list } => (list, None),
        PackageDelivery::Bundled { bundle, source_map } => {
            (source_map.into_iter().collect(), Some(bundle.0))
        }
    };
    if !entry_assets.is_empty() {
        drop(assets.insert(name.clone(), entry_assets));
    }
    if let Some(file) = bundle {
        drop(bundles.files.insert(name.clone(), file));
    }
    drop(dependencies.insert(name, entry.dependency));
    (dependencies, assets, bundles)
}

/// A validated `.min.js` bundle path inside a package.
struct MinJsBundlePath(AssetPath);

impl MinJsBundlePath {
    fn parse(path: AssetPath) -> Result<Self, Error> {
        let is_min_js = path
            .as_path()
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.ends_with(".min.js"));
        is_min_js
            .then_some(())
            .ok_or_else(|| Error::BundleFile { path: path.as_path().to_owned() })?;
        Ok(Self(path))
    }
}

/// How an entry's package files are vendored and served.
enum PackageDelivery {
    Standard { assets: Vec<AssetPath> },
    Bundled { bundle: MinJsBundlePath, source_map: Option<AssetPath> },
}

/// A checked dependency and the files and registry configured for it.
struct CheckedEntry {
    name: PackageName,
    dependency: Dependency,
    delivery: PackageDelivery,
    registry: Option<RegistryUrl>,
}

fn scope_routes(
    path: &Path,
    entries: &[CheckedEntry],
    named: &[NamedRegistry],
) -> Validated<BTreeMap<String, RegistryUrl>, Problem> {
    let declared = named.iter().flat_map(|entry| {
        entry.scopes.iter().map(|scope| (entry.name.as_str(), scope.as_str(), &entry.url))
    });
    let inline = entries.iter().filter_map(|entry| {
        Some((entry.name.as_str(), entry.name.scope()?, entry.registry.as_ref()?))
    });
    let (routes, problems) = inline.chain(declared).fold(
        (BTreeMap::new(), Vec::new()),
        |(mut routes, mut problems), route| {
            record_scope_route(path, &mut routes, &mut problems, route);
            (routes, problems)
        },
    );
    match NonEmptyVec::from_iter_non_empty(problems) {
        None => Ok(routes),
        Some(problems) => Err(problems),
    }
}

fn record_scope_route(
    path: &Path,
    routes: &mut BTreeMap<String, RegistryUrl>,
    problems: &mut Vec<Problem>,
    (name, scope, registry): (&str, &str, &RegistryUrl),
) {
    match routes.entry(scope.to_owned()) {
        btree_map::Entry::Vacant(slot) => {
            slot.insert(registry.clone());
        }
        btree_map::Entry::Occupied(existing) if existing.get() != registry => {
            #[expect(
                clippy::disallowed_methods,
                reason = "accumulates all scope route conflicts in a single fold pass"
            )]
            problems.push(Problem::Entry {
                path: path.to_path_buf(),
                name: name.to_owned(),
                cause: Error::RegistryConflict { scope: scope.to_owned() },
            });
        }
        btree_map::Entry::Occupied(_) => {}
    }
}

fn parse_registry_scope(name: &str, scope: String) -> Validated<PackageScope, Problem> {
    scope.parse::<PackageScope>().map_err(|_| {
        NonEmptyVec::from(Problem::File(Error::RegistryScope { name: name.to_owned(), scope }))
    })
}

fn parse_named_registry(name: String, raw: RawRegistry) -> Validated<NamedRegistry, Problem> {
    let scopes =
        collect_validated(raw.scopes.into_iter().map(|scope| parse_registry_scope(&name, scope)));
    let url = RegistryUrl::try_from(raw.url.as_str())
        .map_err(|error| NonEmptyVec::from(Problem::File(Error::RegistryUrl(error))));
    let (scopes, url) = zip_validated(scopes, url)?;
    Ok(NamedRegistry { name, url, scopes, strict_ssl: raw.strict_ssl.unwrap_or(true) })
}

fn tls_policies_by_url(named: &[NamedRegistry]) -> Validated<BTreeMap<RegistryUrl, bool>, Problem> {
    let (policies, problems) =
        named.iter().fold((BTreeMap::new(), Vec::new()), |(mut policies, mut problems), entry| {
            record_tls_policy(&mut policies, &mut problems, entry);
            (policies, problems)
        });
    match NonEmptyVec::from_iter_non_empty(problems) {
        None => Ok(policies),
        Some(problems) => Err(problems),
    }
}

fn record_tls_policy(
    policies: &mut BTreeMap<RegistryUrl, bool>,
    problems: &mut Vec<Problem>,
    entry: &NamedRegistry,
) {
    match policies.entry(entry.url.clone()) {
        btree_map::Entry::Vacant(slot) => {
            slot.insert(entry.strict_ssl);
        }
        btree_map::Entry::Occupied(existing) if *existing.get() != entry.strict_ssl => {
            #[expect(
                clippy::disallowed_methods,
                reason = "accumulates all TLS policy conflicts in a single fold pass"
            )]
            problems.push(Problem::File(Error::RegistryTlsConflict {
                name: entry.name.clone(),
                url: entry.url.clone(),
            }));
        }
        btree_map::Entry::Occupied(_) => {}
    }
}

fn checked_registry(name: &PackageName, url: &str) -> Result<RegistryUrl, Error> {
    if name.scope().is_none() {
        return Err(Error::RegistryWithoutScope);
    }
    RegistryUrl::try_from(url).map_err(Error::RegistryUrl)
}

fn parse_entry_registry(
    name: Option<&PackageName>,
    has_version: bool,
    registry: Option<&str>,
) -> Validated<Option<RegistryUrl>, Error> {
    match (registry, has_version) {
        (None, _) => Ok(None),
        (Some(_), false) => Err(NonEmptyVec::from(Error::RegistryWithoutScope)),
        (Some(url), true) => match name {
            Some(pkg) => checked_registry(pkg, url).map(Some).map_err(NonEmptyVec::from),
            None => RegistryUrl::try_from(url)
                .map(|_| None)
                .map_err(|e| NonEmptyVec::from(Error::RegistryUrl(e))),
        },
    }
}

fn parse_delivery(
    bundle: Option<AssetPath>,
    loader: Option<Loader>,
    assets: Vec<AssetPath>,
) -> Validated<PackageDelivery, Error> {
    let Some(bundle) = bundle else {
        return Ok(PackageDelivery::Standard { assets });
    };
    let settings_ok = loader == Some(Loader::Bundle)
        && match assets.as_slice() {
            [] => true,
            [map] => map.as_path() == bundle.as_path().with_extension("js.map"),
            _ => false,
        };
    let settings =
        settings_ok.then_some(()).ok_or_else(|| NonEmptyVec::from(Error::BundleSettings));
    let bundle_path = MinJsBundlePath::parse(bundle).map_err(NonEmptyVec::from);
    let ((), min_js) = zip_validated(settings, bundle_path)?;
    let source_map = assets.into_iter().next();
    Ok(PackageDelivery::Bundled { bundle: min_js, source_map })
}

fn parse_dependency(
    path: &Path,
    key: &str,
    raw: RawDependency,
) -> Validated<CheckedEntry, Problem> {
    raw.into_checked_entry(key).map_err(|errors| {
        errors.map(|cause| Problem::Entry { path: path.to_path_buf(), name: key.to_owned(), cause })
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
        .filter_map(|(name, dependency)| Some((name, dependency.into_source().path_in(&dir)?)))
        .collect();
    Ok(FetchEntries {
        libraries,
        bundles: file.bundles,
        assets: file.assets,
        pins: file.pins,
        routes: file.routes,
        vendor: file.vendor,
    })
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
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FetchEntries {
    pub(crate) bundles: Bundles,
    pub(crate) routes: Routes,
    /// Optional `[vendor]` settings.
    pub vendor: Option<VendorConfig>,
    /// Each path dependency: its key and library directory.
    pub libraries: Vec<(PackageName, PathBuf)>,
    /// The paths each entry lists to copy as they are.
    pub assets: Assets,
    /// The `[pins]`.
    pub pins: Pins,
}

/// A config read for the resolver: the directory its paths are relative to,
/// the registry packages its libraries ask for, its pins, and the registry
/// routes from TOML and `.npmrc`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a config does nothing until the plan goes on from it"]
pub struct Config {
    dir: PathBuf,
    requirements: resolve::Requirements,
    preferred_versions: resolve::PreferredVersions,
    registries: Registries,
    routes: Routes,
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
        Self {
            dir,
            requirements: Vec::new(),
            preferred_versions: BTreeMap::new(),
            registries,
            routes: Routes { default: None, scopes: BTreeMap::new(), strict_ssl: BTreeMap::new() },
        }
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
        Ok(Self::from_entries(dir, file, registries))
    }

    pub(crate) fn from_entries(dir: PathBuf, file: ConfigEntries, registries: Registries) -> Self {
        let requirements = file
            .dependencies
            .into_iter()
            .filter_map(registry_entry)
            .map(|(name, range)| (name, Requirement { range, by: Requester::Project }))
            .collect();
        let preferred_versions = file.pins.versions();
        let registries = registries.with_routes(&file.routes);
        Self { dir, requirements, preferred_versions, registries, routes: file.routes }
    }

    pub(crate) fn check_scope_route(
        &self,
        scope: &str,
        registry: &RegistryUrl,
    ) -> Result<(), Error> {
        self.routes
            .scopes
            .get(scope)
            .is_none_or(|url| url == registry)
            .then_some(())
            .ok_or_else(|| Error::RegistryConflict { scope: scope.to_owned() })
    }

    pub(crate) fn with_toml_route(
        self,
        name: &PackageName,
        registry: RegistryUrl,
    ) -> Result<Self, Error> {
        let scope = name.scope().ok_or(Error::RegistryWithoutScope)?;
        self.check_scope_route(scope, &registry)?;
        Ok(Self {
            routes: self.routes.with_scope_route(scope, registry.clone()),
            registries: self.registries.scoped(scope, registry),
            ..self
        })
    }

    /// The same config with `scope` sent to `registry` as well: all a pure
    /// step may change of what `.npmrc` answered. It adds or moves one scope;
    /// it cannot drop a registry or touch a token.
    pub fn scoped(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { registries: self.registries.scoped(scope, registry), ..self }
    }

    /// The registries of TOML and `.npmrc`, and the tokens of `.npmrc`.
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
    pub(crate) fn path_in(&self, dir: &Path) -> Option<PathBuf> {
        match self {
            Self::Path(path) => Some(dir.join(path)),
            Self::Registry(_) => None,
        }
    }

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
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// The selected Sofi table and the path to report if an edit fails.
struct SettingsTable<'a> {
    table: &'a mut dyn TableLike,
    path: &'a Path,
}

/// A named registry to add or replace in a config document.
pub(crate) struct NamedRegistryEdit<'a> {
    pub(crate) name: &'a str,
    pub(crate) url: &'a RegistryUrl,
    pub(crate) scopes: &'a [String],
    pub(crate) strict_ssl: bool,
}

impl ConfigDocument {
    /// The config file `path` with `text`; an empty text is an empty file. A
    /// pin that does not parse is an error, so no edit drops it silently.
    ///
    /// # Errors
    ///
    /// The text is invalid TOML, a Cargo metadata path component is not a table,
    /// or the pins are invalid.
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
        let location = ConfigLocation::of(path);
        validate_settings_path(doc.as_table(), location.settings_path(), path)?;
        let pins = parse_pins(&doc, location, path)?;
        Ok(Self { doc, pins, path: path.to_path_buf(), location })
    }

    /// Deserialize the parsed document. Only a TOML error needs the original
    /// text again: `DocumentMut` no longer carries line and column spans.
    pub(crate) fn entries_for_resolution(
        &self,
        original: Option<&str>,
    ) -> Result<(PathBuf, ConfigEntries), Vec<Problem>> {
        let raw =
            deserialize_table(self.location, toml_edit::de::Deserializer::from(self.doc.clone()));
        let raw = raw.or_else(|_| match original {
            Some(text) => table(&self.path, text),
            None => table(&self.path, &self.text()),
        });
        validate_file(&self.path, raw).map_err(NonEmptyVec::into_vec)
    }

    pub(crate) fn empty_config(&self, registries: Registries) -> Config {
        Config::empty(self.path.parent().map(Path::to_owned).unwrap_or_default(), registries)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn into_edit(self) -> (PathBuf, String) {
        (self.path, self.doc.to_string())
    }

    fn dependency(&self, name: &str) -> Option<&Item> {
        self.settings()?.get(DEPENDENCIES)?.as_table_like()?.get(name)
    }

    pub(crate) fn contains_dependency(&self, name: &str) -> bool {
        self.dependency(name).is_some()
    }

    /// A broken source is allowed here: add is about to replace it.
    pub(crate) fn range_of(&self, name: &PackageName) -> Option<Range> {
        match source_in(self.dependency(name.as_str())?).ok()? {
            Source::Registry(range) => Some(range),
            Source::Path(_) => None,
        }
    }

    pub(crate) fn stored_pins(&self) -> &Pins {
        &self.pins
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
        collect_validated(
            self.entries(DEPENDENCIES).map(|(name, item)| source_of(&self.path, name, item)),
        )
        .map_err(NonEmptyVec::into_vec)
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
        Some(self.dependency(name)?.as_table_like()?.get(OUTPUT)?.as_str()?.to_owned())
    }

    pub(crate) fn registry_of(&self, name: &PackageName) -> Result<Option<RegistryUrl>, Error> {
        let entry = self.dependency(name.as_str());
        let url = entry.map(|entry| text_of(entry, REGISTRY)).transpose()?.flatten();
        url.map(|url| checked_registry(name, url)).transpose()
    }

    /// The doc with the entry `edit` describes, created when missing.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is not a table, or the output is not UTF-8.
    pub fn with_dependency(self, edit: &DependencyEdit) -> Result<Self, Error> {
        self.edit_settings(|settings| set_dependency(settings, edit))
    }

    pub(crate) fn with_build_backend(self, backend: Backend) -> Result<Self, Error> {
        self.edit_settings(|s| set_build_backend(s, backend))
    }

    /// The doc with `[vendor] dir = "<dir>"` set, created when missing.
    ///
    /// # Errors
    ///
    /// `[vendor]` is not a table, or `dir` is not UTF-8.
    pub fn with_vendor_dir(self, dir: &Path) -> Result<Self, Error> {
        self.edit_settings(|settings| set_vendor_dir(settings, dir))
    }

    /// Set one npm scope while preserving endpoint policies and other routes.
    pub(crate) fn with_scope_registry(
        self,
        scope: &str,
        url: &RegistryUrl,
        no_strict_ssl: bool,
    ) -> Result<Self, Error> {
        self.edit_settings(|settings| registry_edit::set_scope(settings, scope, url, no_strict_ssl))
    }

    /// The doc with the named registry updated, leaving other tables in place.
    pub(crate) fn with_named_registry(self, edit: &NamedRegistryEdit<'_>) -> Result<Self, Error> {
        self.edit_settings(|settings| set_named_registry(settings, edit))
    }

    /// The doc with the default registry updated, keeping its comments.
    pub(crate) fn with_default_registry(self, url: &RegistryUrl) -> Result<Self, Error> {
        self.edit_settings(|settings| write_registry_url(settings.table, url))
    }

    /// The doc without the entry `name`.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is missing or not a table.
    pub fn without_dependency(self, name: &str) -> Result<Self, Error> {
        self.edit_settings(|settings| remove_dependency(settings, name))
    }

    /// The document with the new pins at their original position.
    /// An unchanged pin set preserves the original text, including comments.
    #[must_use]
    pub fn with_pins(self, pins: &Pins) -> Self {
        replace_pins(self, pins)
    }

    /// The text of the doc, with the comments and layout it was read with.
    #[must_use]
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The table the config keys are in: the document, or the metadata table
    /// of a `Cargo.toml`.
    fn settings(&self) -> Option<&dyn TableLike> {
        self.location
            .settings_path()
            .iter()
            .try_fold(self.doc.as_item(), |item, &key| item.get(key))?
            .as_table_like()
    }

    /// Edit the selected settings and return the document only after a successful change.
    fn edit_settings(
        mut self,
        edit: impl FnOnce(SettingsTable<'_>) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        self.apply_to_settings(edit)?;
        Ok(self)
    }

    fn apply_to_settings<R>(&mut self, edit: impl FnOnce(SettingsTable<'_>) -> R) -> R {
        let keys = self.location.settings_path();
        let path = &self.path;
        edit_table_at(self.doc.as_table_mut(), keys, |table| edit(SettingsTable { table, path }))
    }

    /// The `(key, item)` pairs of the table `key`, none when it is missing.
    fn entries(&self, key: &'static str) -> impl Iterator<Item = (&str, &Item)> {
        self.settings()
            .and_then(|root| root.get(key))
            .and_then(Item::as_table_like)
            .into_iter()
            .flat_map(TableLike::iter)
    }
}

/// Get or create the registry tables under the selected Sofi settings.
fn registry_tables<'a>(
    settings: &'a mut dyn TableLike,
    path: &Path,
) -> Result<&'a mut dyn TableLike, Error> {
    let mut implicit = Table::new(); // mut: implicit parents omit empty headers.
    implicit.set_implicit(true);
    settings
        .entry("registries")
        .or_insert(Item::Table(implicit))
        .as_table_like_mut()
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key: "registries" })
}

fn write_registry_url(table: &mut dyn TableLike, url: &RegistryUrl) -> Result<(), Error> {
    let Some(item) = table.get_mut(REGISTRY) else {
        drop(table.insert(REGISTRY, value(url.as_str())));
        return Ok(());
    };
    let old = item
        .as_value_mut()
        .filter(|value| value.is_str())
        .ok_or(Error::NotAString { key: REGISTRY })?;
    let mut replacement = Value::from(url.as_str()); // mut: reuse the old value's formatting.
    *replacement.decor_mut() = old.decor().clone();
    *old = replacement;
    Ok(())
}

fn registry_table<'a>(
    entries: &'a mut dyn TableLike,
    name: &str,
    path: &Path,
) -> Result<&'a mut dyn TableLike, Error> {
    entries
        .entry(name)
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key: "registries" })
}

/// Writes the new settings into a registry's table.
fn set_named_registry(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    edit: &NamedRegistryEdit<'_>,
) -> Result<(), Error> {
    let table = registry_table(registry_tables(settings, path)?, edit.name, path)?;
    let scopes = edit.scopes.iter().map(String::as_str).collect::<toml_edit::Array>();
    drop(table.insert("url", value(edit.url.as_str())));
    drop(table.insert("scopes", value(scopes)));
    if edit.strict_ssl {
        drop(table.remove("strict-ssl"));
    } else {
        drop(table.insert("strict-ssl", value(false)));
    }
    Ok(())
}

fn remove_dependency(
    SettingsTable { table, path }: SettingsTable<'_>,
    name: &str,
) -> Result<(), Error> {
    let entries = table
        .get_mut(DEPENDENCIES)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_owned() })?;
    drop(entries.remove(name));
    Ok(())
}

fn set_build_backend(
    SettingsTable { table, path }: SettingsTable<'_>,
    backend: Backend,
) -> Result<(), Error> {
    let build = table
        .entry("build")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key: "build" })?;
    set(build, "backend", backend.name());
    Ok(())
}

fn set_vendor_dir(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    dir: &Path,
) -> Result<(), Error> {
    let text = dir.to_str().ok_or_else(|| Error::VendorDirNotUtf8 { path: dir.to_owned() })?;
    let vendor_table = settings
        .entry(VENDOR)
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| Error::VendorNotATable { path: path.to_owned() })?;
    set(vendor_table, "dir", text);
    Ok(())
}

/// Writes `edit` into the selected `[dependencies]` table.
fn set_dependency(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    edit: &DependencyEdit,
) -> Result<(), Error> {
    let entries = settings
        .entry(DEPENDENCIES)
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_owned() })?;
    let state = entries.get(edit.name.as_str()).map(Entry::of).unwrap_or(Entry::Missing);
    if let Some(range) = bare_range(edit, &state) {
        drop(entries.insert(edit.name.as_str(), value(range)));
        return Ok(());
    }
    let new_table = !matches!(state, Entry::Table);
    if let Entry::Bare(range) = state {
        let table: InlineTable = [(VERSION, range)].into_iter().collect();
        drop(entries.insert(edit.name.as_str(), Item::Value(Value::InlineTable(table))));
    }
    let entry = entries
        .entry(edit.name.as_str())
        .or_insert(Item::Value(Value::InlineTable(InlineTable::new())))
        .as_table_like_mut()
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_path_buf() })?;
    apply_dependency_edit(entry, edit, new_table)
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
fn source_of(config: &Path, name: &str, item: &Item) -> Validated<(String, Source), Problem> {
    source_in(item).map(|source| (name.to_owned(), source)).map_err(|problem| {
        NonEmptyVec::from(Problem::Entry {
            path: config.to_path_buf(),
            name: name.to_owned(),
            cause: problem,
        })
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

/// Write changed pins at their original position, or beside `[dependencies]`.
fn replace_pins(mut doc: ConfigDocument, pins: &Pins) -> ConfigDocument {
    if same_recorded_pins(&doc.pins, pins) {
        return doc;
    }
    doc.apply_to_settings(|settings| {
        let table = pins.iter().map(|(name, pin)| (name.as_str(), pin_item(pin))).collect();
        let position = [PINS, DEPENDENCIES]
            .into_iter()
            .find_map(|key| settings.table.get(key)?.as_table()?.position());
        drop(settings.table.insert(PINS, Item::Table(placed(table, position))));
    });
    ConfigDocument { pins: pins.clone(), ..doc }
}

/// Semver equality ignores build metadata, which the pin records verbatim.
fn same_recorded_pins(current: &Pins, requested: &Pins) -> bool {
    current == requested
        && current
            .iter()
            .zip(requested.iter())
            .all(|((_, old), (_, new))| old.version.build() == new.version.build())
}

fn parse_pins(doc: &DocumentMut, location: ConfigLocation, path: &Path) -> Result<Pins, Error> {
    let settings = location
        .settings_path()
        .iter()
        .try_fold(doc.as_item(), |item, &key| item.get(key))
        .and_then(Item::as_table_like);
    let Some(pins_item) = settings.and_then(|table| table.get(PINS)) else {
        return Ok(Pins::default());
    };
    let toml_err = |msg: String| Error::Toml {
        path: path.to_path_buf(),
        source: Box::new(<toml_edit::de::Error as serde::de::Error>::custom(msg)),
    };
    let pins_table =
        pins_item.as_table_like().ok_or_else(|| toml_err(format!("{PINS} must be a table")))?;
    pins_table.iter().map(|(name, item)| parse_pin_entry(name, item).map_err(toml_err)).collect()
}

fn parse_pin_entry(name: &str, item: &Item) -> Result<(PackageName, Pin), String> {
    let package = name.parse::<PackageName>().map_err(|err| err.to_string())?;
    let table = item.as_table_like().ok_or_else(|| format!("pin {name} must be a table"))?;
    if let Some((unknown, _)) = table.iter().find(|(key, _)| !matches!(*key, VERSION | INTEGRITY)) {
        return Err(format!("unknown field `{unknown}`, expected `{VERSION}` or `{INTEGRITY}`"));
    }
    let version = table
        .get(VERSION)
        .and_then(Item::as_str)
        .ok_or_else(|| format!("pin {name} is missing string field `{VERSION}`"))
        .and_then(|text| Version::parse(text).map_err(|err| err.to_string()))?;
    let integrity = table
        .get(INTEGRITY)
        .and_then(Item::as_str)
        .ok_or_else(|| format!("pin {name} is missing string field `{INTEGRITY}`"))
        .and_then(|text| text.parse::<Integrity>().map_err(|err| err.to_string()))?;
    Ok((package, Pin { version, integrity }))
}

/// Serde also accepts positional arrays for structs. An editable Cargo metadata path
/// may contain only tables, including inline tables.
fn validate_settings_path(
    table: &dyn TableLike,
    keys: &[&'static str],
    path: &Path,
) -> Result<(), Error> {
    let Some((&key, rest)) = keys.split_first() else { return Ok(()) };
    let Some(item) = table.get(key) else { return Ok(()) };
    let child = item
        .as_table_like()
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key })?;
    validate_settings_path(child, rest, path)
}

/// Edit the validated table path in place, creating any missing tables.
fn edit_table_at<R>(
    table: &mut dyn TableLike,
    path: &[&str],
    edit: impl FnOnce(&mut dyn TableLike) -> R,
) -> R {
    let Some((&key, rest)) = path.split_first() else { return edit(table) };
    if let Some(child) = table.get_mut(key).and_then(Item::as_table_like_mut) {
        return edit_table_at(child, rest, edit);
    }
    let mut child = Table::new();
    let result = edit_table_at(&mut child, rest, edit);
    drop(table.insert(key, Item::Table(child)));
    result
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

/// Writes `edit` into its `entry`.
fn apply_dependency_edit(
    entry: &mut dyn TableLike,
    edit: &DependencyEdit,
    new_table: bool,
) -> Result<(), Error> {
    // An entry has one source: the new one replaces the other key.
    match &edit.source {
        SourceEdit::Set(Source::Registry(range)) => {
            drop(entry.remove(PATH));
            set(entry, VERSION, range.as_str());
        }
        SourceEdit::Set(Source::Path(path)) => {
            drop(entry.remove(VERSION));
            drop(entry.remove(REGISTRY));
            set(entry, PATH, path);
        }
        SourceEdit::Keep => {}
    }
    let (backend, output) = match &edit.kind {
        DependencyKind::Library { backend, output } => (backend, output),
        DependencyKind::BuildScript => {
            drop(entry.get("bundle").is_none().then(|| entry.remove("loader")));
            [
                OUTPUT,
                BACKEND,
                "types",
                "layout",
                "only",
                "except",
                "rename",
                "strip-prefix",
                "used",
                "import-base",
            ]
            .into_iter()
            .fold((), |(), key| drop(entry.remove(key)));
            return Ok(());
        }
        DependencyKind::Script => return Ok(()),
    };
    if let Some(backend) = backend {
        set(entry, BACKEND, backend.name());
    }
    let needs_default_output = new_table || (backend.is_some() && !entry.contains_key(OUTPUT));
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
fn registry_conflict_entry(problem: &Problem) -> Option<(&str, &str)> {
    let Problem::Entry { name, cause: Error::RegistryConflict { scope }, .. } = problem else {
        return None;
    };
    Some((name.as_str(), scope.as_str()))
}

#[cfg(test)]
mod tests {
    use core::{error::Error, fmt::Debug};

    use rstest::rstest;

    use super::{Error as ConfigError, *};

    type Outcome = Result<(), Box<dyn Error>>;

    #[rstest]
    #[case::digit("3d-viewer", "_3d_viewer")]
    #[case::keyword("@acme/type", "_type")]
    #[case::edition_2024("gen", "_gen")]
    #[case::library_root("@acme/lib", "_lib")]
    #[case::binary_root("main", "_main")]
    #[case::punctuation("-", "__")]
    #[case::ordinary("@acme/ui-kit", "ui_kit")]
    fn package_output_uses_a_safe_module_name(#[case] name: &str, #[case] module: &str) -> Outcome {
        assert_eq!(default_output(&name.parse()?), PathBuf::from(format!("src/{module}.rs")));
        Ok(())
    }

    #[test]
    fn named_registry_tls_policy_follows_the_exact_endpoint() {
        let text = r#"
registry = "https://packages.example.com/public/"
[registries.internal]
url = "https://packages.example.com/private/"
scopes = ["@acme"]
strict-ssl = false
[registries.same_endpoint]
url = "https://packages.example.com/private"
scopes = ["@acme"]
strict-ssl = false
[registries.partner]
url = "https://partner.example.com/"
scopes = ["@partner"]
      "#;
        let config = Config::read(Path::new("sofi.toml"), text, Registries::default()).unwrap();
        let resolve = |name: &str| config.registries().of(&name.parse::<PackageName>().unwrap());

        assert!(!resolve("@acme/icons").strict_ssl());
        assert!(resolve("lit").strict_ssl());
        assert!(resolve("@partner/widgets").strict_ssl());
    }

    #[rstest]
    #[case::missing_at("acme")]
    #[case::package("@acme/icons")]
    fn named_registry_requires_npm_scopes(#[case] scope: &str) {
        let text = format!(
            "[registries.internal]\nurl = 'https://npm.example.com/'\nscopes = [{scope:?}]"
        );
        let error = read_file(Path::new("sofi.toml"), &text).unwrap_err();
        assert!(matches!(
            error.as_slice(),
            [Problem::File(ConfigError::RegistryScope { name, scope: invalid })]
                if name == "internal" && invalid == scope
        ));
    }

    #[test]
    fn named_tls_policies_cannot_disagree_for_the_same_normalized_url() {
        let text = r#"
[registries.acme]
url = "https://npm.example.com/repository/"
scopes = ["@acme"]
[registries.partner]
url = "https://npm.example.com/repository"
scopes = ["@partner"]
strict-ssl = false
"#;
        let error = read_file(Path::new("sofi.toml"), text).unwrap_err();
        assert!(matches!(
            error.as_slice(),
            [Problem::File(ConfigError::RegistryTlsConflict { .. })]
        ));
    }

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
    #[case::path("ui = { path = \"ui\" }\n", || Ok(Dependency::WithoutOutput(Source::Path("ui".to_owned()), LibraryOptions::default())))]
    #[case::registry("ui = { version = \"^2\" }\n", || Ok(Dependency::WithoutOutput(Source::Registry("^2".parse()?), LibraryOptions::default())))]
    fn a_source_without_output_has_no_configured_generation(
        #[case] entry: &str,
        #[case] expected: fn() -> Result<Dependency, ParseError>,
    ) -> Outcome {
        let text = format!("[dependencies]\n{entry}");
        let (_, file) = read_file(Path::new("sofi.toml"), &text).map_err(debug)?;
        assert_eq!(file.dependencies.into_values().collect::<Vec<_>>(), [expected()?]);
        Ok(())
    }

    #[test]
    fn codegen_options_are_allowed_without_output_for_build_rs() -> Outcome {
        let text = r#"
[dependencies]
ui = { path = "ui", strip-prefix = "sl-", only = ["sl-*"], except = ["sl-icon"], rename = ["sl-*=acme-*"], types = "dist/types", meta = true, serde = true, tokens = ["tokens.css"], backend = "maud" }
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), text).map_err(debug)?;
        let dep = file.dependencies.get("ui").ok_or("missing ui")?;
        assert!(matches!(
            dep,
            Dependency::WithoutOutput(
                Source::Path(path),
                LibraryOptions {
                    types: Some(types),
                    backend: Some(Backend::Maud),
                    only,
                    except,
                    rename,
                    strip_prefix: Some(prefix),
                    meta: true,
                    serde: true,
                    tokens,
                }
            ) if path == "ui"
                && types == Path::new("dist/types")
                && only.len() == 1
                && except.len() == 1
                && rename.len() == 1
                && prefix == "sl-"
                && *tokens == [PathBuf::from("tokens.css")]
        ));
        Ok(())
    }

    #[rstest]
    #[case::layout("layout = \"modules\"", "layout")]
    #[case::loader("loader = \"bundle\"", "loader")]
    #[case::used("used = true", "used")]
    #[case::import_base("import-base = \"/ui\"", "import-base")]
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
    #[case::script(
        "sofi.toml",
        "[dependencies]\nui = { version = \"^2\", assets = [\"dist/assets\"] }\n",
        "dist/assets"
    )]
    #[case::library(
        "sofi.toml",
        "[dependencies]\nui = { path = \"ui\", output = \"ui.rs\", assets = [\"dist/assets\"] }\n",
        "dist/assets"
    )]
    #[case::metadata(
        "Cargo.toml",
        "[package.metadata.sofi.dependencies]\nui = { version = \"^2\", assets = [\"a\"] }\n",
        "a"
    )]
    fn an_entry_lists_the_assets_to_vendor(
        #[case] file_name: &str,
        #[case] text: &str,
        #[case] asset: &str,
    ) -> Outcome {
        let (_, file) = read_file(Path::new(file_name), text).map_err(debug)?;
        assert_eq!(file.assets, Assets::from([("ui".parse()?, vec![asset.parse()?])]));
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
            "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\", backend = \"maud\", loader = \"bundle\", only = [\"x-*\"], used = true, import-base = \"/ui\", strip-prefix = \"x-\" }\n",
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

    const HASH_LIT: &str = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const HASH_KIT: &str = "sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const HASH_NEW: &str = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    fn add(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        let edit = DependencyEdit {
            name: "@acme/ui-kit".parse::<PackageName>()?,
            source: SourceEdit::Set(Source::Registry("^1.1.0".parse::<Range>()?)),
            kind: DependencyKind::Library { backend: Some(Backend::Maud), output: None },
        };
        let pins = pins_of(&[
            ("lit", "3.3.1", HASH_LIT),
            ("kit", "1.0.0", HASH_KIT),
            ("@acme/ui-kit", "1.1.0", HASH_NEW),
        ])?;
        Ok(doc.with_dependency(&edit)?.with_pins(&pins))
    }

    fn remove(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        Ok(doc.without_dependency("local")?)
    }

    fn update(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        let pins = pins_of(&[("lit", "3.4.0", HASH_NEW), ("kit", "1.0.0", HASH_KIT)])?;
        Ok(doc.with_pins(&pins))
    }

    fn prune(doc: ConfigDocument) -> Result<ConfigDocument, Box<dyn Error>> {
        Ok(doc.with_pins(&pins_of(&[("lit", "3.3.1", HASH_LIT)])?))
    }

    #[rstest]
    #[case::package("package = 1\n", "package")]
    #[case::metadata("[package]\nname = \"app\"\nmetadata = 1\n", "metadata")]
    #[case::sofi("[package.metadata]\nsofi = 1\n", "sofi")]
    #[case::positional_package("package = [{}]\n", "package")]
    #[case::positional_metadata("[package]\nmetadata = [{}]\n", "metadata")]
    #[case::empty_array("package.metadata.sofi = []\n", "sofi")]
    #[case::array_of_tables("[[package.metadata.sofi]]\n", "sofi")]
    fn a_value_on_the_way_to_the_metadata_table_is_named(
        #[case] text: &str,
        #[case] key: &'static str,
    ) {
        let path = Path::new("Cargo.toml");
        assert_eq!(
            ConfigDocument::parse(path, text).err(),
            Some(ConfigError::MetadataNotATable { path: path.to_path_buf(), key })
        );
    }

    #[test]
    fn writing_pins_only_creates_cargo_metadata_when_needed() -> Outcome {
        let path = Path::new("Cargo.toml");
        let original = "[package]\nname = 'app' # keep this\n";
        let doc = ConfigDocument::parse(path, original)?.with_pins(&Pins::default());
        assert_eq!(doc.text(), original);
        let pins =
            pins_of(&[("lit", "1.0.0", "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")])?;
        let updated = doc.with_pins(&pins);
        assert_eq!(updated.pins(), pins);
        assert_eq!(ConfigDocument::parse(path, &updated.text())?.pins(), pins);
        Ok(())
    }

    #[test]
    fn unchanged_nonempty_pins_keep_their_formatting() -> Outcome {
        let text = "[pins]\nlit = { version = '1.0.0', integrity = 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=' } # known archive\n";
        let doc = ConfigDocument::parse(Path::new("sofi.toml"), text)?;
        let pins = doc.pins();
        assert_eq!(doc.with_pins(&pins).text(), text);
        Ok(())
    }

    #[test]
    fn replacing_build_metadata_writes_the_exact_pin_version() -> Outcome {
        let integrity = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let text =
            format!("[pins]\nlit = {{ version = '1.0.0+old', integrity = '{integrity}' }}\n");
        let path = Path::new("sofi.toml");
        let doc = ConfigDocument::parse(path, &text)?;
        let requested = pins_of(&[("lit", "1.0.0+new", integrity)])?;
        let updated = doc.with_pins(&requested);
        let stored = ConfigDocument::parse(path, &updated.text())?.pins();
        assert_eq!(stored.get("lit").unwrap().version.to_string(), "1.0.0+new");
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

    #[test]
    fn read_file_accumulates_errors_across_registry_registries_and_dependencies() {
        let text = r#"
registry = "not-a-url"

[registries.broken]
url = "also-bad"
scopes = ["no-at", "@acme/pkg"]

[dependencies]
bad_entry = { layout = "modules", bundle = "not-min.js" }
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        assert!(
            problems.iter().any(|p| matches!(p, Problem::File(ConfigError::RegistryUrl(_)))),
            "expected default registry URL error in {problems:?}"
        );
        assert_eq!(
            problems
                .iter()
                .filter(|p| matches!(p, Problem::File(ConfigError::RegistryScope { .. })))
                .count(),
            2,
            "expected both invalid scopes in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: ConfigError::NoSource, .. } if name == "bad_entry"
            )),
            "expected NoSource in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: ConfigError::KeyWithoutOutput { key: "layout" }, .. }
                    if name == "bad_entry"
            )),
            "expected KeyWithoutOutput in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: ConfigError::BundleSettings, .. }
                    if name == "bad_entry"
            )),
            "expected BundleSettings in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: ConfigError::BundleFile { .. }, .. }
                    if name == "bad_entry"
            )),
            "expected BundleFile in {problems:?}"
        );
        assert!(problems.len() >= 7, "expected all 7+ problems, got {problems:?}");
    }

    #[test]
    fn duplicate_scope_routes_report_all_conflicts_deterministically() {
        let text = r#"
[registries.first]
url = "https://one.example.com/"
scopes = ["@acme", "@ui"]

[registries.second]
url = "https://two.example.com/"
scopes = ["@acme", "@ui"]

[dependencies]
"@acme/a" = "^1"
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        let conflicts: Vec<_> = problems.iter().filter_map(registry_conflict_entry).collect();
        assert_eq!(conflicts, [("second", "@acme"), ("second", "@ui")]);
    }

    #[test]
    fn single_pass_fold_preserves_bundled_source_map_and_standard_assets() -> Outcome {
        let text = r#"
[dependencies]
bundled = { version = "^1", bundle = "dist/app.min.js", loader = "bundle", assets = ["dist/app.min.js.map"] }
plain = { version = "^2", assets = ["dist/icons"] }
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), text).map_err(debug)?;
        assert_eq!(
            file.bundles.files.get("bundled").map(AssetPath::as_path),
            Some(Path::new("dist/app.min.js"))
        );
        assert_eq!(
            file.assets,
            Assets::from([
                ("bundled".parse()?, vec!["dist/app.min.js.map".parse()?]),
                ("plain".parse()?, vec!["dist/icons".parse()?]),
            ])
        );
        assert_eq!(file.bundles.roots.len(), 2);
        Ok(())
    }

    #[test]
    fn config_document_parse_rejects_invalid_pins_without_reparse() {
        let text = r#"
[dependencies]
lit = "^3"

[pins]
lit = { version = "not-a-version", integrity = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" }
"#;
        let err = ConfigDocument::parse(Path::new("sofi.toml"), text).unwrap_err();
        assert!(matches!(err, ConfigError::Toml { .. }), "expected Error::Toml, got {err:?}");
    }

    #[test]
    fn parses_vendor_table_in_sofi_toml_and_cargo_metadata() -> Outcome {
        let toml_text = r#"
[vendor]
dir = "public/vendor"
url-prefix = "/assets/vendor/"
used = true
bundle = true
scan = ["src", "crates/pages/src", "templates"]

[dependencies]
lit = "^3"
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), toml_text).map_err(debug)?;
        let vendor = file.vendor.ok_or("missing vendor")?;
        assert_eq!(vendor.dir, PathBuf::from("public/vendor"));
        assert_eq!(vendor.url_prefix.as_ref().map(ImportBase::as_str), Some("/assets/vendor"));
        assert!(vendor.used);
        assert!(vendor.bundle);
        assert_eq!(vendor.scan, ["src", "crates/pages/src", "templates"]);

        let cargo_text = r#"
[package]
name = "demo"
version = "0.1.0"

[package.metadata.sofi.vendor]
dir = "static/vendor"
url-prefix = "https://cdn.example.com/vendor"
used = true

[package.metadata.sofi.dependencies]
lit = "^3"
"#;
        let (_, cargo_file) = read_file(Path::new("Cargo.toml"), cargo_text).map_err(debug)?;
        let cargo_vendor = cargo_file.vendor.ok_or("missing cargo vendor")?;
        assert_eq!(cargo_vendor.dir, PathBuf::from("static/vendor"));
        assert_eq!(
            cargo_vendor.url_prefix.as_ref().map(ImportBase::as_str),
            Some("https://cdn.example.com/vendor")
        );
        assert!(cargo_vendor.used);
        assert!(!cargo_vendor.bundle);
        Ok(())
    }

    #[test]
    fn rejects_empty_vendor_dir_and_invalid_url_prefix() {
        let empty = "[vendor]\ndir = \"  \"\n[dependencies]\nlit = \"^3\"\n";
        let empty_err = read_file(Path::new("sofi.toml"), empty).unwrap_err();
        assert_eq!(empty_err.len(), 1);

        let bad_prefix =
            "[vendor]\ndir = \"vendor\"\nurl-prefix = \"relative\"\n[dependencies]\nlit = \"^3\"\n";
        let prefix_err = read_file(Path::new("sofi.toml"), bad_prefix).unwrap_err();
        assert_eq!(prefix_err.len(), 1);

        let bad_scan = "[vendor]\ndir = \"vendor\"\nscan = [\"\", \"/abs/src\"]\n[dependencies]\nlit = \"^3\"\n";
        let scan_err = read_file(Path::new("sofi.toml"), bad_scan).unwrap_err();
        assert_eq!(scan_err.len(), 2);
    }
}
