//! Configuration parsing and edits for `sofi.toml` and `[package.metadata.sofi]`.
//!
//! [`ConfigDocument`] preserves the source text across edits. The CLI handles file I/O.

mod budget;
mod edit;
mod validation;
mod vendor;

use alloc::collections::{BTreeMap, BTreeSet};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub use budget::{BudgetError, BundleBudget};
#[cfg(feature = "cli")]
pub(crate) use edit::NamedRegistryEdit;
pub use edit::{ConfigDocument, DependencyEdit, DependencyKind, SourceEdit};
pub use sofi_types::codegen::{DataAttributeName, InvalidDataAttributeName};
use sofi_types::{
    codegen::{Backend, CodegenSettings, RenameRule, TagGlob},
    import_base::{ImportBase, ImportBaseProblem},
    package_name::PackageName,
    pin::Pins,
    range::{ParseError, Range},
    registry_url::{RedactedUrl, RegistryUrl},
};
#[cfg(feature = "cli")]
pub(crate) use validation::read_validated;
pub use validation::{read_file, read_lockfile, select_config_file};
pub(crate) use vendor::Bundles;
pub use vendor::{AssetPath, AssetPathError, Assets};

use crate::npmrc::Routes;
#[cfg(feature = "cli")]
use crate::{
    npmrc::Registries,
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

// Even a name or scope can contain a misplaced registry URL. Keep the
// original fields for callers while omitting credentials from the display.
pub(crate) fn displayed_value(text: &str) -> alloc::borrow::Cow<'_, str> {
    if text.contains(":/") || text.contains("//") || (text.contains(':') && text.contains('@')) {
        RedactedUrl::from(text).to_string().into()
    } else {
        text.into()
    }
}

/// Something wrong with the text of the config file.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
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
    NoDependencies {
        /// The config file.
        path: PathBuf,
    },
    /// The `version` of a registry dependency is not an npm range.
    #[error(transparent)]
    Range(#[from] ParseError),
    /// A table without `output` has a key that only means something with one.
    #[error("{key} has no meaning without output")]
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
    #[error("bundle {} must name a .min.js file", displayed_value(&path.display().to_string()))]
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
    #[error("[vendor] scan entry {:?} must be a non-empty relative path or glob", displayed_value(.pattern))]
    InvalidVendorScan {
        /// The invalid pattern.
        pattern: String,
    },
    /// An `import-base` or `[vendor] url-prefix` is invalid.
    #[error(transparent)]
    ImportBase(#[from] ImportBaseProblem),
    /// A dependency has neither `path` nor `version`.
    #[error("it has neither path nor version")]
    NoSource,
    /// The `path` or `version` of a dependency is not a string.
    #[error("{key} is not a string")]
    NotAString {
        /// The key.
        key: &'static str,
    },
    /// A dependency has both `path` and `version`.
    #[error("it has both path and version")]
    TwoSources,
    /// Only scoped npm dependencies may set a registry.
    #[error("registry requires a scoped npm package and a version")]
    RegistryWithoutScope,
    /// A registry address is not a valid npm registry URL.
    #[error("registry is not an npm registry URL")]
    RegistryUrl(#[source] ParseError),
    /// Two declarations route one scope to different registries.
    #[error("conflicting registry URLs for {scope}")]
    RegistryConflict {
        /// The npm scope.
        scope: String,
    },
    /// A named registry refers to a value that is not an npm scope.
    #[error("registry {} has an invalid npm scope {:?}", displayed_value(.name), displayed_value(.scope))]
    RegistryScope {
        /// The registry name in the config.
        name: String,
        /// The invalid scope as written.
        scope: String,
    },
    /// An argument to the scope setter is not a package scope.
    #[error("invalid npm scope")]
    InvalidPackageScope,
    /// Two named declarations disagree about TLS at the same endpoint.
    #[error("registry {} has conflicting strict-ssl settings for {}", displayed_value(.name), url.as_str())]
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

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Toml { .. } => Details::coded("SOFI0200"),
            Self::TomlEdit { .. } => Details::coded("SOFI0201"),
            Self::NoDependencies { .. } => Details::registered("SOFI0202"),
            Self::Range(inner) | Self::RegistryUrl(inner) => inner.details(),
            Self::KeyWithoutOutput { key } => Details::coded("SOFI0203")
                .with_help(format!("set output to generate code, or drop {key}")),
            Self::BundleSettings => Details::coded("SOFI0204"),
            Self::BundleFile { .. } => Details::coded("SOFI0205"),
            Self::OutputNotUtf8 { .. } => Details::coded("SOFI0206"),
            Self::EmptyVendorDir => Details::registered("SOFI0207"),
            Self::VendorDirNotUtf8 { .. } => Details::coded("SOFI0208"),
            Self::VendorNotATable { .. } => Details::coded("SOFI0209"),
            Self::InvalidVendorScan { .. } => Details::coded("SOFI0210"),
            Self::ImportBase(inner) => inner.details(),
            Self::NoSource => Details::registered("SOFI0211"),
            Self::NotAString { .. } => Details::coded("SOFI0212"),
            Self::TwoSources => Details::registered("SOFI0213"),
            Self::RegistryWithoutScope => Details::coded("SOFI0214"),
            Self::RegistryConflict { scope } => Details::coded("SOFI0215")
                .with_help(format!("use one registry URL for all packages in {scope}")),
            Self::RegistryScope { .. } => Details::registered("SOFI0216"),
            Self::InvalidPackageScope => Details::registered("SOFI0217"),
            Self::RegistryTlsConflict { .. } => Details::registered("SOFI0218"),
            Self::DependenciesNotATable { .. } => Details::coded("SOFI0219"),
            Self::MetadataNotATable { .. } => Details::coded("SOFI0220"),
        }
    }
}

/// A problem of the text of the config file, and where it is.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// Of the file as a whole.
    #[error(transparent)]
    File(Error),
    /// Of one dependency or named registry entry.
    #[error("{}: the entry {} cannot be used", path.display(), displayed_value(.name))]
    Entry {
        /// The config file.
        path: PathBuf,
        /// The dependency key.
        name: String,
        /// What is wrong with it.
        #[source]
        cause: Error,
    },
}

impl crate::diagnostics::Diagnostic for Problem {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::File(inner) => inner.details(),
            Self::Entry { cause, .. } => Details::default().caused_by(cause),
        }
    }
}

/// Where the config is written: a `sofi.toml` of its own, or the
/// `[package.metadata.sofi]` table of a `Cargo.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigLocation {
    SofiToml,
    CargoToml,
}

impl ConfigLocation {
    fn from_path(path: &Path) -> Self {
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
        match ConfigLocation::from_path(path) {
            ConfigLocation::SofiToml => format!("[{key}]"),
            ConfigLocation::CargoToml => format!("[package.metadata.sofi.{key}]"),
        }
    }
}

/// Configures bundle and build-script output. `module` defaults to `ui.rs`.
///
/// # Examples
///
/// ```
/// # use sofi_core::config::{BuildConfig, InvalidDataAttributeName};
/// # fn main() -> Result<(), InvalidDataAttributeName> {
/// let build = BuildConfig {
///     data_attributes: Some(["data-id".parse()?].into()),
///     ..BuildConfig::default()
/// };
/// assert!(build.data_attributes.as_ref().is_some_and(|names| names.contains("data-id")));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildConfig {
    /// Minify concatenated CSS in CLI vendor and sync bundles before hashing.
    pub minify_css: bool,
    /// Inclusive limits for final bundle bytes.
    #[serde(deserialize_with = "sofi_types::record::named")]
    pub budget: BundleBudget,
    /// Filename included from `OUT_DIR`.
    pub module: Option<String>,
    /// Backend for libraries without an explicit codegen output.
    pub backend: Option<Backend>,
    /// Exact `data-*` names checked by typed Maud templates. Omitting the list
    /// allows any name; an empty list allows none.
    #[serde(rename = "data-attributes")]
    pub data_attributes: Option<BTreeSet<DataAttributeName>>,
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
    pub(crate) dependency_order: Vec<PackageName>,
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

    /// Returns configured dependencies in TOML declaration order.
    pub fn ordered_dependencies(&self) -> impl Iterator<Item = (&PackageName, &Dependency)> {
        self.dependency_order.iter().filter_map(|name| self.dependencies.get_key_value(name))
    }

    /// Returns configured package `assets` in TOML dependency declaration order.
    pub fn ordered_assets(&self) -> impl Iterator<Item = (&PackageName, &[AssetPath])> {
        self.dependency_order
            .iter()
            .filter_map(|name| self.assets.get(name).map(|paths| (name, paths.as_slice())))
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
    fetch_inputs(path, text).map(|(entries, _)| entries)
}

/// Keeps the dependencies for commands that need component filters after locating packages.
pub(crate) fn fetch_inputs(
    path: &Path,
    text: &str,
) -> Result<(FetchEntries, BTreeMap<PackageName, Dependency>), Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    let libraries = file
        .dependencies
        .iter()
        .filter_map(|(name, dependency)| {
            let source = match dependency {
                Dependency::WithOutput(library) => &library.source,
                Dependency::WithoutOutput(source, _) => source,
            };
            source.path_in(&dir).map(|library| (name.clone(), library))
        })
        .collect();
    let entries = FetchEntries {
        libraries,
        bundles: file.bundles,
        dependency_order: file.dependency_order,
        assets: file.assets,
        pins: file.pins,
        routes: file.routes,
        vendor: file.vendor,
    };
    Ok((entries, file.dependencies))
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
    pub(crate) dependency_order: Vec<PackageName>,
    /// Optional `[vendor]` settings.
    pub vendor: Option<VendorConfig>,
    /// Each path dependency: its key and library directory.
    pub libraries: Vec<(PackageName, PathBuf)>,
    /// The paths each entry lists to copy as they are.
    pub assets: Assets,
    /// The `[pins]`.
    pub pins: Pins,
}

/// Formats a `sofi.lock` document with `pins`, preserving existing comments and layout.
///
/// # Errors
///
/// Returns an [`Error`] if `existing` is invalid TOML or contains malformed pins.
///
/// # Examples
///
/// ```
/// use sofi_core::{config::format_lockfile, pin::Pins};
///
/// # fn main() -> Result<(), sofi_core::config::Error> {
/// let text = format_lockfile("# lock\n", &Pins::default())?;
/// assert_eq!(text, "# lock\n");
/// # Ok(())
/// # }
/// ```
pub fn format_lockfile(existing: &str, pins: &Pins) -> Result<String, Error> {
    Ok(ConfigDocument::parse(Path::new("sofi.lock"), existing)?.with_pins(pins).text())
}

#[cfg(feature = "cli")]
pub(crate) fn has_inline_cargo_pins(text: &str) -> bool {
    text.parse::<toml_edit::DocumentMut>().is_ok_and(|doc| {
        doc.get("package")
            .and_then(|p| p.get("metadata"))
            .and_then(|m| m.get("sofi"))
            .and_then(|s| s.get("pins"))
            .is_some()
    })
}

#[cfg(feature = "cli")]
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

#[cfg(feature = "cli")]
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
            routes: Routes {
                default: None,
                scopes: BTreeMap::new(),
                strict_ssl: BTreeMap::new(),
                named: None,
            },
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
#[cfg(feature = "cli")]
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

fn checked_registry(name: &PackageName, url: &str) -> Result<RegistryUrl, Error> {
    if name.scope().is_none() {
        return Err(Error::RegistryWithoutScope);
    }
    RegistryUrl::try_from(url).map_err(Error::RegistryUrl)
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
    use alloc::collections::BTreeSet;
    use core::{error::Error as _, fmt::Debug};
    use std::path::{Path, PathBuf};

    use crate::diagnostics::Diagnostic as _;
    use rstest::rstest;
    use sofi_types::{
        codegen::Backend,
        import_base::{ImportBase, ImportBaseProblem},
        integrity::Integrity,
        package_name::PackageName,
        pin::{Pin, Pins},
        range::{ParseError, Range, Version},
        registry_url::RegistryUrl,
    };

    use crate::{
        TestResult,
        config::{
            BuildConfig, Dependency, Error, LibraryOptions, Problem, Source, default_output,
            edit::{ConfigDocument, DependencyEdit, DependencyKind, SourceEdit},
            format_lockfile, read_lockfile, registry_conflict_entry,
            validation::{read_file, select_config_file},
            vendor::{AssetPath, AssetPathError, Assets},
        },
        file::{self, File},
    };
    #[cfg(feature = "cli")]
    use crate::{
        config::{Config, has_inline_cargo_pins},
        error,
        npmrc::Registries,
    };

    #[test]
    fn ordered_dependencies_and_assets_preserve_toml_declaration_order() {
        let text = r#"
[dependencies]
"@zeta/tokens" = { version = "^1", assets = ["z.css", "a.css"] }
"@middle/plain" = "^1"
"@alpha/kit" = { path = "kit", output = "src/ui.rs", assets = ["kit.css"] }
"#;
        let (_, entries) = read_file(Path::new("sofi.toml"), text).unwrap();
        let deps: Vec<&str> =
            entries.ordered_dependencies().map(|(name, _)| name.as_str()).collect();
        assert_eq!(deps, ["@zeta/tokens", "@middle/plain", "@alpha/kit"]);
        let assets: Vec<(&str, Vec<&Path>)> = entries
            .ordered_assets()
            .map(|(name, paths)| (name.as_str(), paths.iter().map(AssetPath::as_path).collect()))
            .collect();
        assert_eq!(
            assets,
            [
                ("@zeta/tokens", vec![Path::new("z.css"), Path::new("a.css")]),
                ("@alpha/kit", vec![Path::new("kit.css")]),
            ]
        );
    }

    #[test]
    fn data_attributes_distinguish_omitted_and_empty_lists() {
        let path = Path::new("sofi.toml");
        let (_, open) = read_file(path, "[dependencies]").unwrap();
        assert_eq!(open.build.data_attributes, None);
        let (_, closed) = read_file(path, "[dependencies]\n[build]\ndata-attributes = []").unwrap();
        assert_eq!(closed.build.data_attributes, Some(BTreeSet::new()));
    }

    #[test]
    fn data_attributes_keep_exact_spellings_and_collapse_duplicates() {
        let build: BuildConfig = toml_edit::de::from_str(
            "data-attributes = ['data-v2:row_id.x-y', 'data-id', 'data-id']",
        )
        .unwrap();
        let names = build.data_attributes.unwrap();
        assert_eq!(names.len(), 2);
        assert!(names.contains("data-id"));
        assert!(names.contains("data-v2:row_id.x-y"));
    }

    #[test]
    fn data_attributes_reject_invalid_names() {
        let messages = [
            "data-attributes = ['id']",
            "data-attributes = ['data-']",
            "data-attributes = ['data-*']",
            "data-attributes = ['data-ID']",
            "data-attributes = ['data-bad name']",
        ]
        .map(|toml| toml_edit::de::from_str::<BuildConfig>(toml).unwrap_err().message().to_owned());
        insta::assert_snapshot!(messages.join("\n"));
    }

    #[cfg(feature = "cli")]
    #[test]
    fn invalid_entries_keep_distinct_codes_and_their_context() {
        let text = r#"[dependencies]
ui = { version = "latest", output = "src/ui.rs", import-base = "/" }
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        let aggregate = error::Error::from(problems);
        let codes = aggregate
            .related()
            .unwrap()
            .map(|problem| problem.diagnostic_source().unwrap().code().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(codes, ["SOFI0251", "SOFI0242"]);
        assert!(
            aggregate
                .related()
                .unwrap()
                .all(|problem| problem.to_string().contains("the entry ui"))
        );
    }

    #[test]
    fn a_registry_problem_delegates_the_code_without_exposing_credentials() {
        let text = "registry = 'https://private-marker@npm.example'";
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        assert_eq!(problems[0].code().unwrap(), "SOFI0259");
        assert!(!format!("{problems:?}").contains("private-marker"));
    }

    #[rstest]
    #[case::digit("3d-viewer", "_3d_viewer")]
    #[case::keyword("@acme/type", "_type")]
    #[case::edition_2024("gen", "_gen")]
    #[case::library_root("@acme/lib", "_lib")]
    #[case::binary_root("main", "_main")]
    #[case::punctuation("-", "__")]
    #[case::ordinary("@acme/ui-kit", "ui_kit")]
    fn package_output_uses_a_safe_module_name(
        #[case] name: &str,
        #[case] module: &str,
    ) -> TestResult {
        assert_eq!(default_output(&name.parse()?), PathBuf::from(format!("src/{module}.rs")));
        Ok(())
    }

    #[cfg(feature = "cli")]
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
        std::assert_matches!(
            error.as_slice(),
            [Problem::File(Error::RegistryScope { name, scope: invalid })]
                if name == "internal" && invalid == scope
        );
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
        std::assert_matches!(error.as_slice(), [Problem::File(Error::RegistryTlsConflict { .. })]);
    }

    /// The pin of `version` with `integrity`.
    fn pin(version: &str, integrity: &str) -> TestResult<Pin> {
        Ok(Pin { version: Version::parse(version)?, integrity: integrity.parse::<Integrity>()? })
    }

    /// `@acme/ui-kit@^1.1.0` added with maud to a doc with one path entry,
    /// and lit pinned.
    fn edited() -> TestResult<(ConfigDocument, Pins)> {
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

    #[cfg(feature = "cli")]
    #[test]
    fn a_script_is_a_root_of_the_resolution() -> TestResult {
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
    ) -> TestResult {
        let text = format!("[dependencies]\n{entry}");
        let (_, file) = read_file(Path::new("sofi.toml"), &text).map_err(debug)?;
        assert_eq!(file.dependencies.into_values().collect::<Vec<_>>(), [expected()?]);
        Ok(())
    }

    #[test]
    fn codegen_options_are_allowed_without_output_for_build_rs() -> TestResult {
        let text = r#"
[dependencies]
ui = { path = "ui", strip-prefix = "sl-", only = ["sl-*"], except = ["sl-icon"], rename = ["sl-*=acme-*"], types = "dist/types", meta = true, serde = true, tokens = ["tokens.css"], backend = "maud" }
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), text).map_err(debug)?;
        let dep = file.dependencies.get("ui").ok_or("missing ui")?;
        std::assert_matches!(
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
        );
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
            cause: Error::KeyWithoutOutput { key },
        };
        assert_eq!(read_file(path, &text).err(), Some(vec![entry]));
    }

    #[rstest]
    #[case::plain("dist/assets", "dist/assets")]
    #[case::dot_slash("./dist/assets", "dist/assets")]
    #[case::file("dist/a.svg", "dist/a.svg")]
    fn a_relative_path_is_an_asset(#[case] text: &str, #[case] kept: &str) -> TestResult {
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
    ) -> TestResult {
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
    fn an_entry_written_again_keeps_its_assets() -> TestResult {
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
    fn a_new_entry_and_the_pins_are_written_as_inline_tables() -> TestResult {
        insta::assert_snapshot!(edited()?.0.text());
        Ok(())
    }

    #[test]
    fn what_the_doc_writes_the_reader_reads_back() -> TestResult {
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
    fn doc_reader_gives(text: &str, problem: Error) -> TestResult {
        let config = Path::new("sofi.toml");
        let entry =
            Problem::Entry { path: config.to_path_buf(), name: "both".to_owned(), cause: problem };
        assert_eq!(ConfigDocument::parse(config, text)?.dependencies().err(), Some(vec![entry]));
        Ok(())
    }

    #[rstest]
    #[case::version("[dependencies]\nboth = { version = 1, output = \"o.rs\" }\n", "version")]
    #[case::path("[dependencies]\nboth = { path = 1, output = \"o.rs\" }\n", "path")]
    fn a_key_that_is_not_a_string_is_reported_as_one(
        #[case] text: &str,
        #[case] key: &'static str,
    ) -> TestResult {
        doc_reader_gives(text, Error::NotAString { key })
    }

    #[test]
    fn a_registry_source_replaces_the_path_of_an_entry() -> TestResult {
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
    fn a_built_entry_drops_the_keys_of_generated_code() -> TestResult {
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
    fn a_script_dependency_is_a_bare_range_that_gen_skips() -> TestResult {
        let doc = ConfigDocument::parse(
            Path::new("sofi.toml"),
            "[dependencies]\nhtmx = { version = \"^1\" }\n",
        )?;
        let text = doc
            .with_dependency(&script("htmx.org", "^2.0.0")?)?
            .with_dependency(&script("alpinejs", "^3.0.0")?)?
            .text();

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
    fn a_key_that_is_no_package_name_is_an_error_of_its_entry() -> TestResult {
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
    fn a_library_over_a_bare_range_becomes_a_table() -> TestResult {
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
    fn the_metadata_table_reads_as_a_config_file() -> TestResult {
        let (dir, file) = read_file(Path::new("app/Cargo.toml"), METADATA).map_err(debug)?;
        assert_eq!(dir, Path::new("app"));
        assert_eq!(file.dependencies.len(), 1);
        let doc = ConfigDocument::parse(Path::new("app/Cargo.toml"), METADATA)?;
        assert_eq!(doc.names(), ["local"]);
        assert_eq!(doc.output_of("local").as_deref(), Some("l.rs"));
        Ok(())
    }

    #[test]
    fn a_bad_key_in_the_metadata_points_into_the_cargo_toml() -> TestResult {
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

    type Operation = fn(ConfigDocument) -> TestResult<ConfigDocument>;

    fn pins_of(pins: &[(&str, &str, &str)]) -> TestResult<Pins> {
        pins.iter()
            .map(|(name, version, integrity)| Ok((name.parse()?, pin(version, integrity)?)))
            .collect()
    }

    const HASH_LIT: &str = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const HASH_KIT: &str = "sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const HASH_NEW: &str = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    fn add(doc: ConfigDocument) -> TestResult<ConfigDocument> {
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

    #[test]
    fn inline_edit_creates_dependencies_pins_and_vendor_in_cargo_metadata() {
        let path = Path::new("Cargo.toml");
        let doc =
            ConfigDocument::parse(path, "[package.metadata]\nsofi = { build = {}, }\n").unwrap();
        let edited = add(doc).unwrap().with_vendor_dir(Path::new("vendor")).unwrap();
        let (_, config) = read_file(path, &edited.text()).unwrap();
        assert!(config.dependencies.contains_key("@acme/ui-kit"));
        assert_eq!(config.pins, edited.pins());
        assert_eq!(config.vendor.unwrap().dir, Path::new("vendor"));
    }

    fn remove(doc: ConfigDocument) -> TestResult<ConfigDocument> {
        Ok(doc.without_dependency("local")?)
    }

    fn update(doc: ConfigDocument) -> TestResult<ConfigDocument> {
        let pins = pins_of(&[("lit", "3.4.0", HASH_NEW), ("kit", "1.0.0", HASH_KIT)])?;
        Ok(doc.with_pins(&pins))
    }

    fn prune(doc: ConfigDocument) -> TestResult<ConfigDocument> {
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
            Some(Error::MetadataNotATable { path: path.to_path_buf(), key })
        );
    }

    #[rstest]
    #[case::pin("pins.lit = ['1.0.0', 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=']")]
    #[case::registry("registries.corp = ['https://registry.example', ['@corp'], false]")]
    #[case::vendor("vendor = ['vendor', '/public', true, true, []]")]
    #[case::build("build = [true]")]
    fn guarantee_settings_require_named_fields(#[case] invalid: &str) {
        let text = format!("{invalid}\n[dependencies]\nlit = '^1'\n");
        let problems = read_file(Path::new("sofi.toml"), &text).unwrap_err();
        std::assert_matches!(problems.as_slice(), [Problem::File(Error::Toml { .. })]);
    }

    #[rstest]
    #[case::package("package = [{ sofi = { dependencies = {} } }]")]
    #[case::metadata("package.metadata = [{ dependencies = {} }]")]
    #[case::sofi("package.metadata.sofi = ['https://registry.example', {}, {dir='v'}, {}, {}, {}]")]
    fn guarantee_config_requires_tables_throughout_the_cargo_path(#[case] text: &str) {
        let path = Path::new("Cargo.toml");
        let problems = read_file(path, text).unwrap_err();
        std::assert_matches!(problems.as_slice(), [Problem::File(Error::Toml { .. })]);
        std::assert_matches!(
            ConfigDocument::parse(path, text),
            Err(Error::MetadataNotATable { .. })
        );
    }

    #[rstest]
    #[case::array("['1.0.0', 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=']")]
    #[case::unknown(
        "{ version='1.0.0', integrity='sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=', extra=1 }"
    )]
    fn guarantee_both_pin_readers_reject_non_records(#[case] pin: &str) {
        let path = Path::new("Cargo.toml");
        let text = format!("[package.metadata.sofi]\ndependencies = {{}}\npins.lit = {pin}\n");
        std::assert_matches!(ConfigDocument::parse(path, &text), Err(Error::Toml { .. }));
        let problems = read_file(path, &text).unwrap_err();
        std::assert_matches!(problems.as_slice(), [Problem::File(Error::Toml { .. })]);
    }

    #[test]
    fn writing_pins_only_creates_cargo_metadata_when_needed() -> TestResult {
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
    fn unchanged_nonempty_pins_keep_their_formatting() -> TestResult {
        let text = "[pins]\nlit = { version = '1.0.0', integrity = 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=' } # known archive\n";
        let doc = ConfigDocument::parse(Path::new("sofi.toml"), text)?;
        let pins = doc.pins();
        assert_eq!(doc.with_pins(&pins).text(), text);
        Ok(())
    }

    #[test]
    fn replacing_build_metadata_writes_the_exact_pin_version() -> TestResult {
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
    ) -> TestResult {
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
            problems.iter().any(|p| matches!(p, Problem::File(Error::RegistryUrl(_)))),
            "expected default registry URL error in {problems:?}"
        );
        assert_eq!(
            problems
                .iter()
                .filter(|p| matches!(p, Problem::File(Error::RegistryScope { .. })))
                .count(),
            2,
            "expected both invalid scopes in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: Error::NoSource, .. } if name == "bad_entry"
            )),
            "expected NoSource in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: Error::KeyWithoutOutput { key: "layout" }, .. }
                    if name == "bad_entry"
            )),
            "expected KeyWithoutOutput in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: Error::BundleSettings, .. }
                    if name == "bad_entry"
            )),
            "expected BundleSettings in {problems:?}"
        );
        assert!(
            problems.iter().any(|p| matches!(
                p,
                Problem::Entry { name, cause: Error::BundleFile { .. }, .. }
                    if name == "bad_entry"
            )),
            "expected BundleFile in {problems:?}"
        );
        assert!(problems.len() >= 7, "expected all 7+ problems, got {problems:?}");
    }

    #[test]
    fn registry_checks_follow_written_version_even_when_source_or_name_is_invalid() {
        let text = r#"[dependencies]
"@a/one" = { path = "app", version = "1", registry = "bad" }
"@a/two" = { path = "app", registry = "bad" }
"bad/name" = { version = "latest", registry = "bad" }
"plain" = { version = "1", registry = "bad" }
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        let causes: Vec<_> = problems
            .iter()
            .map(|problem| match problem {
                Problem::Entry { cause, .. } | Problem::File(cause) => cause,
            })
            .collect();
        std::assert_matches!(
            causes.as_slice(),
            [
                Error::TwoSources,
                Error::RegistryUrl(_),
                Error::RegistryWithoutScope,
                Error::Range(_),
                Error::Range(_),
                Error::RegistryUrl(_),
                Error::RegistryWithoutScope,
            ],
            "{problems:?}"
        );
    }

    #[cfg(feature = "cli")]
    #[test]
    fn moving_duplicate_scopes_keeps_comments_and_uses_the_first_alias() -> TestResult {
        let text = "[registries.old]
url = 'https://old.example/'
scopes = [
  '@keep', # keep
  '@move', # remove
  # middle
  '@move', # remove again
  '@other', # other
  '@move', # end
]
[registries.first]
url = 'https://new.example/'
scopes = ['@first']
[registries.second]
url = 'https://new.example'
scopes = ['@second']
";
        let doc = ConfigDocument::parse(Path::new("sofi.toml"), text)?;
        let url = RegistryUrl::try_from("https://new.example/")?;
        let edited =
            doc.with_scope_registry("@move", &url, crate::npmrc::TlsVerification::Required)?.text();
        let expected = text
            .replace("  '@move', # remove\n", "")
            .replace("  '@move', # remove again\n", "")
            .replace("  '@move', # end\n", "")
            .replace("['@first']", "['@first', \"@move\"]");
        assert_eq!(edited, expected);
        Ok(())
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
    fn single_pass_fold_preserves_bundled_source_map_and_standard_assets() -> TestResult {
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
        std::assert_matches!(err, Error::Toml { .. });
    }

    #[test]
    fn parses_vendor_table_in_sofi_toml_and_cargo_metadata() -> TestResult {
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
    fn absent_dependencies_require_a_registry_or_vendor_table() -> TestResult {
        let path = Path::new("sofi.toml");
        assert_eq!(
            read_file(path, "").unwrap_err(),
            [Problem::File(Error::NoDependencies { path: path.into() })]
        );
        let (_, file) = read_file(path, "[vendor]\ndir = 'assets'\n").map_err(debug)?;
        assert!(file.dependencies.is_empty());
        assert_eq!(file.vendor.ok_or("missing vendor")?.dir, Path::new("assets"));
        Ok(())
    }

    #[test]
    fn vendor_errors_keep_their_order_between_registry_errors() {
        let text = r#"registry = "bad-default"
[vendor]
dir = ""
url-prefix = "/"
scan = ["/first", "src", "/last"]
[registries.other]
url = "bad-other"
scopes = ["invalid"]
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err();
        assert_eq!(
            problems,
            [
                Problem::File(Error::RegistryUrl(
                    RegistryUrl::try_from("bad-default").unwrap_err()
                )),
                Problem::File(Error::EmptyVendorDir),
                Problem::File(Error::ImportBase(ImportBaseProblem::Root)),
                Problem::File(Error::InvalidVendorScan { pattern: "/first".into() }),
                Problem::File(Error::InvalidVendorScan { pattern: "/last".into() }),
                Problem::File(Error::RegistryScope {
                    name: "other".into(),
                    scope: "invalid".into()
                }),
                Problem::File(Error::RegistryUrl(RegistryUrl::try_from("bad-other").unwrap_err())),
            ]
        );
    }

    #[rstest]
    #[case::empty_dir("dir = ''", Error::EmptyVendorDir)]
    #[case::prefix("dir = 'assets'\nurl-prefix = '/'", Error::ImportBase(ImportBaseProblem::Root))]
    #[case::absolute_scan("dir = 'vendor'\nscan = ['/src']", Error::InvalidVendorScan { pattern: "/src".into() })]
    fn vendor_errors_survive_without_dependencies(#[case] settings: &str, #[case] expected: Error) {
        let text = format!("[vendor]\n{settings}\n");
        let errors = read_file(Path::new("sofi.toml"), &text).unwrap_err();
        assert_eq!(errors, [Problem::File(expected)]);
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

    #[test]
    fn read_and_format_lockfile_preserve_comments_and_reject_unknown_fields() -> TestResult {
        let pins = pins_of(&[("lit", "3.3.1", HASH_LIT)])?;
        let existing = "# generated lockfile\n\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let formatted = format_lockfile(existing, &pins)?;
        assert!(formatted.starts_with("# generated lockfile\n\n[pins]\n"));
        assert_eq!(read_lockfile(Path::new("sofi.lock"), &formatted).map_err(debug)?, pins);

        let extra = "[dependencies]\nlit = \"^3\"\n";
        let problems = read_lockfile(Path::new("sofi.lock"), extra).unwrap_err();
        assert!(matches!(problems.as_slice(), [Problem::File(Error::Toml { .. })]));
        Ok(())
    }

    #[cfg(feature = "cli")]
    #[rstest]
    #[case(
        "[package]\nname = \"app\"\n[package.metadata.sofi.dependencies]\nlit = \"^3\"\n",
        false
    )]
    #[case(
        "[package]\nname = \"app\"\n[package.metadata.sofi.pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n",
        true
    )]
    fn inline_cargo_pins_detection(#[case] text: &str, #[case] expected: bool) {
        assert_eq!(has_inline_cargo_pins(text), expected);
    }
}
