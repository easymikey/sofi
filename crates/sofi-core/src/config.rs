//! Configuration parsing and edits for `sofi.toml` and `sofi.lock`.
//!
//! `ConfigDocument` edits standalone settings. The CLI handles file I/O.

mod budget;
#[cfg(feature = "cli")]
mod edit;
mod validation;
mod vendor;

use crate::diagnostics::Diagnostic as _;
use crate::diagnostics::coded;
use alloc::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub use budget::{BudgetError, BundleBudget};
#[cfg(feature = "cli")]
pub use edit::ConfigDocument;
pub use sofi_types::codegen::{DataAttributeName, InvalidDataAttributeName};
use sofi_types::{
    codegen::TagGlob,
    package_name::PackageName,
    pin::Pins,
    range::{ParseError, Range},
    registry_url::{RedactedUrl, RegistryUrl},
};
#[doc(hidden)]
pub use toml::de::Error as TomlDeError;
#[cfg(feature = "cli")]
pub use validation::read_validated;
pub use validation::{read_file, read_lockfile};
pub(crate) use vendor::Bundles;
pub use vendor::{AssetPath, AssetPathError, Assets};

use crate::registries::{EnvCredentials, Registries, Routes};

/// `name` as a Rust module name.
///
/// # Examples
///
/// ```
/// assert_eq!(sofi_core::config::rust_name("Ui-Kit"), "ui_kit");
/// ```
#[must_use]
pub fn rust_name(name: &str) -> String {
    let module: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect();
    if module.is_empty() {
        return "__".to_owned();
    }
    if matches!(module.as_str(), "_" | "lib" | "main")
        || module.starts_with(|c: char| c.is_ascii_digit())
        || sofi_types::codegen::is_rust_keyword(&module)
    {
        format!("_{module}")
    } else {
        module
    }
}

#[cfg(feature = "cli")]
const DEPENDENCIES: &str = "dependencies";
#[cfg(feature = "cli")]
const PINS: &str = "pins";

/// Code generation options on a `[dependencies]` entry.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LibraryOptions {
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    pub types: Option<PathBuf>,
    /// Globs of the tags to keep.
    pub only: Vec<TagGlob>,
    /// Globs of the tags to drop.
    pub except: Vec<TagGlob>,
    /// Literal tag prefix to omit from generated Rust names.
    pub strip_prefix: Option<String>,
    /// CSS files whose `--*` custom properties become `pub mod tokens` constants.
    pub tokens: Vec<PathBuf>,
}

impl LibraryOptions {
    /// Returns `true` when no codegen option was configured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.types.is_none()
            && self.only.is_empty()
            && self.except.is_empty()
            && self.strip_prefix.is_none()
            && self.tokens.is_empty()
    }
}

/// One `[dependencies]` entry of the config file as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// Where the package comes from.
    pub source: Source,
    /// Code generation filters, prefixes, declarations, and token inputs.
    pub options: LibraryOptions,
}

impl Dependency {
    /// Returns the package source as written in the project.
    ///
    /// # Examples
    /// ```
    /// use sofi_core::config::{Dependency, LibraryOptions, Source};
    /// let lib = Dependency { source: Source::Path("kit".into()), options: LibraryOptions::default() };
    /// assert!(matches!(lib.source(), Source::Path(dir) if dir == "kit"));
    /// ```
    #[must_use]
    pub const fn source(&self) -> &Source {
        &self.source
    }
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
        source: Box<toml::de::Error>,
    },
    /// The config file has no `[dependencies]` table.
    #[error("{} has no [dependencies] table", path.display())]
    NoDependencies {
        /// The config file.
        path: PathBuf,
    },
    /// The `version` of a registry dependency is not an npm range.
    #[error(transparent)]
    Range(#[from] ParseError),
    /// A bundle would be served with incompatible loading settings.
    #[error("when bundle is set, assets may only list its companion .min.js.map file")]
    BundleSettings,
    /// The explicitly selected file is not a minified JavaScript bundle.
    #[error("bundle {} must name a .min.js file", displayed_value(&path.display().to_string()))]
    BundleFile {
        /// The selected file.
        path: PathBuf,
    },
    /// A `[build]` `scan` pattern is empty or absolute.
    #[error("[build] scan entry {:?} must be a non-empty relative path or glob", displayed_value(.pattern))]
    InvalidBuildScan {
        /// The invalid pattern.
        pattern: String,
    },
    /// The `[build]` `url-prefix` is invalid.
    #[error("[build] url-prefix {:?} must be a non-root site-relative path such as \"/vendor\"", displayed_value(.prefix))]
    InvalidUrlPrefix {
        /// The invalid prefix.
        prefix: String,
    },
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
    #[error("[dependencies] of {} is not a table", path.display())]
    DependenciesNotATable {
        /// The config file.
        path: PathBuf,
    },
    /// Pins belong in a versioned lockfile, even when the table is empty.
    #[error("{} contains [pins]; remove it and run `sofi update` to store pins in sofi.lock", path.display())]
    InlinePins {
        /// The standalone config file.
        path: PathBuf,
    },
    /// A reserved project file cannot double as the standalone configuration.
    #[error("use a standalone sofi.toml instead of {} for Sofi settings", path.display())]
    InvalidConfigPath {
        /// The reserved path.
        path: PathBuf,
    },
    /// A setting that should hold a table is a value.
    #[error("{key} of {} is not a table", path.display())]
    SettingNotATable {
        /// The config file.
        path: PathBuf,
        /// The key that holds a value.
        key: &'static str,
    },
    /// A named registry cannot accept another scope because `scopes` is not an array.
    #[error("registries.{}.scopes of {} is not an array", displayed_value(.name), path.display())]
    InvalidScopes {
        /// The config file.
        path: PathBuf,
        /// The destination registry name.
        name: String,
    },
}

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        config_details(self)
    }
}

fn config_details(error: &Error) -> crate::diagnostics::Details<'_> {
    match error {
        Error::Toml { .. } | Error::InlinePins { .. } => coded!("SOFI0200"),
        Error::InvalidConfigPath { .. } => {
            coded!("SOFI0200", "pass --config with the path to your standalone sofi.toml")
        }
        Error::NoDependencies { .. } => {
            coded!("SOFI0202", "Run sofi add <SPEC> to add a dependency.")
        }
        Error::Range(inner) | Error::RegistryUrl(inner) => inner.details(),
        Error::BundleSettings => coded!("SOFI0204"),
        Error::BundleFile { .. } => coded!("SOFI0205"),
        Error::InvalidBuildScan { .. } => coded!("SOFI0210"),
        Error::InvalidUrlPrefix { .. } => coded!("SOFI0240"),
        Error::NoSource => coded!("SOFI0211", "Specify either path or version."),
        Error::NotAString { .. } => coded!("SOFI0212"),
        Error::TwoSources => coded!("SOFI0213", "Keep only one of path and version."),
        Error::RegistryWithoutScope => coded!("SOFI0214"),
        Error::RegistryConflict { scope } => {
            coded!("SOFI0215", format!("use one registry URL for all packages in {scope}"))
        }
        Error::RegistryScope { .. } => {
            coded!("SOFI0216", "Use npm scopes such as @acme.")
        }
        Error::InvalidPackageScope => {
            coded!("SOFI0217", "Use an npm scope such as @acme.")
        }
        Error::RegistryTlsConflict { .. } => coded!(
            "SOFI0218",
            "Use the same strict-ssl setting for all names of the same registry."
        ),
        Error::DependenciesNotATable { .. } => coded!("SOFI0219"),
        Error::SettingNotATable { .. } => coded!("SOFI0220"),
        Error::InvalidScopes { .. } => {
            coded!("SOFI0222", "Use an array such as scopes = [\"@acme\"].")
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
        match self {
            Self::File(inner) | Self::Entry { cause: inner, .. } => inner.details(),
        }
    }
}

fn reject_inline_pins(path: &Path, present: bool) -> Result<(), Error> {
    if present {
        return Err(Error::InlinePins { path: path.to_owned() });
    }
    Ok(())
}

fn check_path(path: &Path) -> Result<(), Error> {
    if path.ends_with("Cargo.toml") || path.ends_with("sofi.lock") {
        return Err(Error::InvalidConfigPath { path: path.to_owned() });
    }
    Ok(())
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
/// assert!(build.data_attributes.iter().flatten().any(|name| name.as_str() == "data-id"));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildConfig {
    /// Minify concatenated CSS in browser bundles before hashing.
    pub minify_css: bool,
    /// Inclusive limits for final bundle bytes.
    #[serde(deserialize_with = "sofi_types::record::named")]
    pub budget: BundleBudget,
    /// Filename included from `OUT_DIR`.
    pub module: Option<String>,
    /// Static site-relative mount path for served bundle assets (defaults to `/vendor`).
    #[serde(rename = "url-prefix")]
    pub url_prefix: Option<String>,
    /// Optional relative directories or glob patterns scanned for component usage.
    pub scan: Vec<String>,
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
    /// The entries by key.
    pub dependencies: BTreeMap<PackageName, Dependency>,
    pub(crate) dependency_order: Vec<PackageName>,
    /// The `assets` of the entries that list some.
    pub assets: Assets,
    /// Pins supplied separately from the sibling `sofi.lock`.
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

    /// Binds credentials to their configured registry hosts and path prefixes.
    ///
    /// # Examples
    /// ```
    /// use sofi_core::config::read_file;
    /// let (_, entries) = read_file("sofi.toml".as_ref(), "[dependencies]").map_err(|e| format!("{e:?}"))?;
    /// assert!(!entries.registries(&Default::default()).is_routed(&"lit".parse().map_err(|e| format!("{e}"))?));
    /// # Ok::<(), String>(())
    /// ```
    pub fn registries(&self, credentials: &EnvCredentials) -> Registries {
        Registries::new(&self.routes, credentials)
    }
}

/// Formats a version 1 `sofi.lock` with pins in package name order.
///
/// # Examples
///
/// ```
/// use sofi_core::{config::format_lockfile, pin::Pins};
///
/// assert_eq!(format_lockfile(&Pins::default()), "version = 1\n\n[pins]\n");
/// ```
#[must_use]
pub fn format_lockfile(pins: &Pins) -> String {
    use core::fmt::Write as _;

    // Package names, semantic versions and SRI digests cannot contain quotes or backslashes.
    let mut text = String::from("version = 1\n\n[pins]\n");
    for (name, pin) in pins.iter() {
        // Writing to a String is infallible.
        let _written = writeln!(
            text,
            "\"{name}\" = {{ version = \"{}\", integrity = \"{}\" }}",
            pin.version, pin.integrity
        );
    }
    text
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
    /// of them, the version an npm range. The source is independent of generation settings.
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
    use std::path::{Path, PathBuf};

    use crate::diagnostics::Diagnostic as _;
    use rstest::rstest;
    use sofi_types::{
        integrity::Integrity,
        package_name::PackageName,
        pin::{Pin, Pins},
        range::{ParseError, Version},
        registry_url::RegistryUrl,
    };

    #[cfg(feature = "cli")]
    use crate::config::ConfigDocument;
    use crate::{
        TestResult,
        config::{
            BuildConfig, Dependency, Error, LibraryOptions, Problem, Source, format_lockfile,
            read_lockfile, registry_conflict_entry, rust_name,
            validation::read_file,
            vendor::{AssetPath, AssetPathError, Assets},
        },
    };

    #[test]
    fn ordered_dependencies_and_assets_preserve_toml_declaration_order() {
        let text = r#"
[dependencies]
"@zeta/tokens" = { version = "^1", assets = ["z.css", "a.css"] }
"@middle/plain" = "^1"
"@alpha/kit" = { path = "kit", assets = ["kit.css"] }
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
        let build: BuildConfig =
            toml::from_str("data-attributes = ['data-v2:row_id.x-y', 'data-id', 'data-id']")
                .unwrap();
        let names = build.data_attributes.unwrap();
        assert_eq!(names.len(), 2);
        assert!(names.iter().any(|name| name.as_str() == "data-id"));
        assert!(names.iter().any(|name| name.as_str() == "data-v2:row_id.x-y"));
    }

    #[rstest]
    #[case("id")]
    #[case("data-")]
    #[case("data-*")]
    #[case("data-ID")]
    #[case("data-bad name")]
    fn data_attributes_reject_invalid_names(#[case] name: &str) {
        let text = format!("data-attributes = ['{name}']");
        let error = toml::from_str::<BuildConfig>(&text).unwrap_err();
        assert_eq!(
            error.message(),
            format!("invalid build.data-attributes entry `{name}`; expected a name like `data-id`")
        );
    }

    #[cfg(feature = "cli")]
    #[test]
    fn invalid_entries_keep_distinct_codes_and_their_context() {
        let text = r#"[dependencies]
ui = { version = "latest", bundle = "invalid.js" }
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
        let codes =
            problems.iter().filter_map(crate::diagnostics::Diagnostic::code).collect::<Vec<_>>();
        assert_eq!(codes, ["SOFI0251", "SOFI0205"]);
        assert!(problems.iter().all(|problem| problem.to_string().contains("the entry ui")));
    }

    #[test]
    fn a_registry_problem_delegates_the_code_without_exposing_credentials() {
        let text = "registry = 'https://private-marker@npm.example'";
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
        assert_eq!(problems[0].code().unwrap(), "SOFI0259");
        assert!(!format!("{problems:?}").contains("private-marker"));
    }

    #[rstest]
    #[case::digit("3d-viewer", "_3d_viewer")]
    #[case::keyword("type", "_type")]
    #[case::edition_2024("gen", "_gen")]
    #[case::library_root("lib", "_lib")]
    #[case::binary_root("main", "_main")]
    #[case::punctuation("-", "__")]
    #[case::ordinary("ui-kit", "ui_kit")]
    fn safe_rust_module_names(#[case] name: &str, #[case] module: &str) {
        assert_eq!(rust_name(name), module);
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
        let (_, settings) = read_file(Path::new("sofi.toml"), text).unwrap();
        let registries = settings.registries(&crate::registries::EnvCredentials::default());
        let resolve = |name: &str| registries.of(&name.parse::<PackageName>().unwrap());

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
        let error = read_file(Path::new("sofi.toml"), &text).unwrap_err().into_vec();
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
        let error = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
        std::assert_matches!(error.as_slice(), [Problem::File(Error::RegistryTlsConflict { .. })]);
    }

    /// The pin of `version` with `integrity`.
    fn pin(version: &str, integrity: &str) -> TestResult<Pin> {
        Ok(Pin { version: Version::parse(version)?, integrity: integrity.parse::<Integrity>()? })
    }

    #[cfg(feature = "cli")]
    #[test]
    fn a_script_is_a_root_of_the_resolution() {
        let text = "[dependencies]\nhtmx = \"^2\"\nlit = { version = \"^3\" }\n";
        let (_, config) = read_file(Path::new("sofi.toml"), text).unwrap();
        let names: Vec<_> = config
            .ordered_dependencies()
            .filter(|(_, entry)| matches!(entry.source(), Source::Registry(_)))
            .map(|(name, _)| name.to_string())
            .collect();
        assert_eq!(names, ["htmx", "lit"]);
    }

    #[rstest]
    #[case::path("ui = { path = \"ui\" }\n", || Ok(Dependency { source: Source::Path("ui".to_owned()), options: LibraryOptions::default() }))]
    #[case::registry("ui = { version = \"^2\" }\n", || Ok(Dependency { source: Source::Registry("^2".parse()?), options: LibraryOptions::default() }))]
    fn a_source_parses_with_default_options(
        #[case] entry: &str,
        #[case] expected: fn() -> Result<Dependency, ParseError>,
    ) {
        let text = format!("[dependencies]\n{entry}");
        let (_, file) = read_file(Path::new("sofi.toml"), &text).unwrap();
        assert_eq!(file.dependencies.into_values().collect::<Vec<_>>(), [expected().unwrap()]);
    }

    #[rstest]
    #[case::build("[build]\nbackend = 'maud'\n[dependencies]\nui = { path = 'ui' }")]
    #[case::library("[dependencies]\nui = { path = 'ui', backend = 'maud' }")]
    #[case::output("[dependencies]\nui = { path = 'ui', output = 'ui.rs' }")]
    #[case::used("[dependencies]\nui = { path = 'ui', used = true }")]
    #[case::vendor("[vendor]\ndir = 'vendor'\n[dependencies]\nui = { path = 'ui' }")]
    fn config_rejects_removed_and_unknown_fields(#[case] text: &str) {
        let errors = read_file(Path::new("sofi.toml"), text).unwrap_err();
        std::assert_matches!(errors.into_vec().as_slice(), [Problem::File(Error::Toml { .. })]);
    }

    #[test]
    fn codegen_options_are_allowed_for_build_rs() {
        let text = r#"
[dependencies]
ui = { path = "ui", strip-prefix = "sl-", only = ["sl-*"], except = ["sl-icon"], types = "dist/types", tokens = ["tokens.css"] }
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), text).unwrap();
        std::assert_matches!(
            file.dependencies.get("ui"),
            Some(Dependency {
                source: Source::Path(path),
                options: LibraryOptions {
                    types: Some(types),
                    only,
                    except,
                    strip_prefix: Some(prefix),
                    tokens,
                },
            }) if path == "ui"
                && types == Path::new("dist/types")
                && only.len() == 1
                && except.len() == 1
                && prefix == "sl-"
                && *tokens == [PathBuf::from("tokens.css")]
        );
    }

    #[rstest]
    #[case::plain("dist/assets", "dist/assets")]
    #[case::dot_slash("./dist/assets", "dist/assets")]
    #[case::file("dist/a.svg", "dist/a.svg")]
    fn a_relative_path_is_an_asset(#[case] text: &str, #[case] kept: &str) {
        assert_eq!(text.parse::<AssetPath>().unwrap().as_path(), Path::new(kept));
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
        "[dependencies]\nui = { path = \"ui\", assets = [\"dist/assets\"] }\n",
        "dist/assets"
    )]
    #[case::custom(
        "app/custom.toml",
        "[dependencies]\nui = { version = \"^2\", assets = [\"a\"] }\n",
        "a"
    )]
    fn an_entry_lists_the_assets_to_vendor(
        #[case] file_name: &str,
        #[case] text: &str,
        #[case] asset: &str,
    ) {
        let (_, file) = read_file(Path::new(file_name), text).unwrap();
        assert_eq!(
            file.assets,
            Assets::from([("ui".parse().unwrap(), vec![asset.parse().unwrap()])])
        );
    }

    #[test]
    fn an_asset_outside_the_package_is_a_problem_of_the_file() {
        let text = "[dependencies]\nui = { version = \"^2\", assets = [\"../a\"] }\n";
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
        assert_eq!(problems.len(), 1);
    }

    #[cfg(feature = "cli")]
    #[test]
    fn edits_preserve_script_and_stylesheet_order_across_round_trips() {
        let path = Path::new("sofi.toml");
        let text = r#"
registry = "https://registry.npmjs.org/"
[build]
scan = ["src"]
[dependencies]
"htmx.org" = { version = "^2", assets = ["base.css"] }
htmx-ext-sse = "^2"
[dependencies.theme]
path = "theme"
assets = ["overrides.css"]
[registries.tools]
url = "https://packages.example/"
scopes = ["@acme"]
"#;
        let ui = "@acme/ui".parse().unwrap();
        let source = Source::Registry("^1".parse().unwrap());
        let added = ConfigDocument::parse(path, text)
            .unwrap()
            .with_dependency(&ui, &source)
            .unwrap()
            .text();
        let (_, entries) = read_file(path, &added).unwrap();
        let names =
            entries.ordered_dependencies().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["htmx.org", "htmx-ext-sse", "theme", "@acme/ui"]);
        let doc = ConfigDocument::parse(path, &added).unwrap();
        assert_eq!(doc.text(), added);
        let removed = doc.without_dependency(&ui).unwrap().text();
        assert_eq!(read_file(path, &removed).unwrap(), read_file(path, text).unwrap());
    }

    #[cfg(feature = "cli")]
    #[test]
    fn replacement_keeps_position_but_readding_moves_a_package_to_the_end() {
        let path = Path::new("sofi.toml");
        let text = r#"dependencies = { "htmx\u002Eorg" = "^1", htmx-ext-sse = "^2" }"#;
        let htmx = "htmx.org".parse().unwrap();
        let version = Source::Registry("^2".parse().unwrap());
        let updated =
            ConfigDocument::parse(path, text).unwrap().with_dependency(&htmx, &version).unwrap();
        let (_, entries) = read_file(path, &updated.text()).unwrap();
        assert_eq!(entries.ordered_dependencies().next().map(|(name, _)| name), Some(&htmx));
        assert_eq!(entries.dependencies.get(&htmx).map(Dependency::source), Some(&version));
        let readded =
            updated.without_dependency(&htmx).unwrap().with_dependency(&htmx, &version).unwrap();
        let (_, reordered) = read_file(path, &readded.text()).unwrap();
        assert_eq!(reordered.ordered_dependencies().last().map(|(name, _)| name), Some(&htmx));
    }

    #[cfg(feature = "cli")]
    #[test]
    fn switching_sources_keeps_options_and_other_entries() {
        let path = Path::new("sofi.toml");
        let text = "[dependencies]\n'@acme/kit' = { version = '^1', registry = 'https://npm.example', assets = ['dist/assets'] }\nlit = '^3'\n";
        let name = "@acme/kit".parse().unwrap();
        let dir = Source::Path("../kit".into());
        let doc = ConfigDocument::parse(path, text).unwrap().with_dependency(&name, &dir).unwrap();
        let (_, local) = read_file(path, &doc.text()).unwrap();
        assert_eq!(local.dependencies.get(&name).map(Dependency::source), Some(&dir));
        assert!(!doc.text().contains("registry"));
        let source = Source::Registry("^2".parse().unwrap());
        let edited = doc
            .with_dependency(&name, &source)
            .unwrap()
            .without_dependency(&"lit".parse().unwrap())
            .unwrap()
            .text();
        assert!(edited.contains("assets = [\"dist/assets\"]"));
        let (_, file) = read_file(path, &edited).unwrap();
        assert_eq!(file.dependencies.len(), 1);
        assert_eq!(file.dependencies.get(&name).map(Dependency::source), Some(&source));
    }

    #[cfg(feature = "cli")]
    #[test]
    fn bare_ranges_and_local_directories_round_trip() {
        let path = Path::new("sofi.toml");
        let doc = ConfigDocument::parse(path, "[dependencies]\nlit = '^2'\n").unwrap();
        let lit = "lit".parse().unwrap();
        let ui = "@acme/ui".parse().unwrap();
        let source = Source::Registry("^3".parse().unwrap());
        let edited = doc
            .with_dependency(&lit, &source)
            .unwrap()
            .with_dependency(&ui, &Source::Path("ui".into()))
            .unwrap();
        assert!(edited.text().contains("lit = \"^3\""));
        let (_, file) = read_file(path, &edited.text()).unwrap();
        let names = file.ordered_dependencies().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names, [&lit, &ui]);
        assert_eq!(file.dependencies.get(&lit).map(Dependency::source), Some(&source));
        assert_eq!(
            file.dependencies.get(&ui).map(Dependency::source),
            Some(&Source::Path("ui".into()))
        );
        assert!(file.pins.is_empty());
    }

    #[test]
    fn a_key_that_is_no_package_name_is_an_error_of_its_entry() {
        let path = Path::new("sofi.toml");
        let text = "[dependencies]\n\"a/b\" = \"^1\"\n";
        let cause = "a/b".parse::<PackageName>().unwrap_err();
        let entry = Problem::Entry {
            path: path.to_path_buf(),
            name: "a/b".to_owned(),
            cause: cause.into(),
        };
        assert_eq!(
            read_file(path, text).err().map(sofi_types::validated::NonEmptyVec::into_vec),
            Some(vec![entry])
        );
    }

    #[rstest]
    #[case("app/Cargo.toml")]
    #[case("app/sofi.lock")]
    fn reserved_files_cannot_be_read_or_edited_as_settings(#[case] path: &str) {
        let path = Path::new(path);
        let [error]: [_; 1] =
            read_file(path, "[dependencies]").unwrap_err().into_vec().try_into().unwrap();
        #[cfg(feature = "cli")]
        {
            let edit_error = ConfigDocument::parse(path, "").unwrap_err();
            assert_eq!(error, Problem::File(edit_error));
        }
        assert!(matches!(error, Problem::File(Error::InvalidConfigPath { .. })));
    }

    #[rstest]
    #[case("[pins]\n")]
    #[case("pins = {}\n")]
    #[case("pins.lit = { version = '1.0.0' }\n")]
    fn inline_pins_explain_how_to_migrate_before_any_edit(#[case] entry: &str) {
        let path = Path::new("app/custom.toml");
        let text = format!("{entry}[dependencies]\nlit = '^1'\n");
        let [error]: [_; 1] = read_file(path, &text).unwrap_err().into_vec().try_into().unwrap();
        #[cfg(feature = "cli")]
        {
            let edit_error = ConfigDocument::parse(path, &text).unwrap_err();
            assert_eq!(error, Problem::File(edit_error));
        }
        assert!(error.to_string().contains("sofi.lock"));
        assert!(error.to_string().contains("sofi update"));
    }

    fn pins_of(pins: &[(&str, &str, &str)]) -> TestResult<Pins> {
        pins.iter()
            .map(|(name, version, integrity)| Ok((name.parse()?, pin(version, integrity)?)))
            .collect()
    }

    const HASH_LIT: &str = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const HASH_KIT: &str = "sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const HASH_NEW: &str = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    #[rstest]
    #[case::registry("registries.corp = ['https://registry.example', ['@corp'], false]")]
    #[case::build("build = [true]")]
    fn guarantee_settings_require_named_fields(#[case] invalid: &str) {
        let text = format!("{invalid}\n[dependencies]\nlit = '^1'\n");
        let problems = read_file(Path::new("sofi.toml"), &text).unwrap_err().into_vec();
        std::assert_matches!(problems.as_slice(), [Problem::File(Error::Toml { .. })]);
    }

    #[rstest]
    #[case::array("['1.0.0', 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=']")]
    #[case::unknown(
        "{ version='1.0.0', integrity='sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=', extra=1 }"
    )]
    fn lockfile_rejects_non_records_and_unknown_pin_fields(#[case] pin: &str) {
        let text = format!("version = 1\n[pins]\nlit = {pin}\n");
        let [issue]: [_; 1] = read_lockfile(Path::new("sofi.lock"), &text)
            .unwrap_err()
            .into_vec()
            .try_into()
            .unwrap();
        assert!(matches!(issue, Problem::File(Error::Toml { .. })));
    }

    #[test]
    fn read_file_accumulates_errors_across_registry_registries_and_dependencies() {
        let text = r#"
registry = "not-a-url"

[registries.broken]
url = "also-bad"
scopes = ["no-at", "@acme/pkg"]

[dependencies]
bad_entry = { bundle = "not-min.js", assets = ["other.css"] }
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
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
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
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
    fn adding_a_scope_requires_an_array_at_the_destination_registry() {
        let path = Path::new("settings/sofi.toml");
        let text = "[registries.tools]\nurl = 'https://npm.example/'\nscopes = '@other'";
        let doc = ConfigDocument::parse(path, text).unwrap();
        let url = RegistryUrl::try_from("https://npm.example").unwrap();
        let error = doc.with_registry(Some("@acme"), &url).unwrap_err();
        assert_eq!(error, Error::InvalidScopes { path: path.into(), name: "tools".into() });
        assert_eq!(error.code(), Some("SOFI0222"));
    }

    #[cfg(feature = "cli")]
    #[test]
    fn moving_duplicate_scopes_only_changes_the_selected_route() {
        let text = "[registries.old]
url = 'https://old.example/'
scopes = ['@keep', '@move', '@move']
[registries.first]
url = 'https://new.example/'
scopes = ['@first']
[registries.second]
url = 'https://new.example'
scopes = ['@second']
";
        let doc = ConfigDocument::parse(Path::new("sofi.toml"), text).unwrap();
        let url = RegistryUrl::try_from("https://new.example/").unwrap();
        let edited = doc.with_registry(Some("@move"), &url).unwrap().text();
        let (_, config) = read_file(Path::new("sofi.toml"), &edited).unwrap();
        let registries = config.registries(&crate::registries::EnvCredentials::default());
        assert_eq!(registries.of(&"@move/pkg".parse().unwrap()).url, url);
        assert_eq!(registries.of(&"@keep/pkg".parse().unwrap()).url.authority(), "old.example");
        assert!(edited.contains("[\"@first\", \"@move\"]"));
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
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
        let conflicts: Vec<_> = problems.iter().filter_map(registry_conflict_entry).collect();
        assert_eq!(conflicts, [("second", "@acme"), ("second", "@ui")]);
    }

    #[test]
    fn single_pass_fold_preserves_bundled_source_map_and_standard_assets() {
        let text = r#"
[dependencies]
bundled = { version = "^1", bundle = "dist/app.min.js", assets = ["dist/app.min.js.map"] }
plain = { version = "^2", assets = ["dist/icons"] }
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), text).unwrap();
        assert_eq!(
            file.bundles.files.get("bundled").map(AssetPath::as_path),
            Some(Path::new("dist/app.min.js"))
        );
        assert_eq!(
            file.assets,
            Assets::from([
                ("bundled".parse().unwrap(), vec!["dist/app.min.js.map".parse().unwrap()]),
                ("plain".parse().unwrap(), vec!["dist/icons".parse().unwrap()]),
            ])
        );
    }

    #[test]
    fn parses_build_url_prefix_and_scan_in_sofi_toml() {
        let toml_text = r#"
[build]
url-prefix = "/assets/vendor/"
scan = ["src", "crates/pages/src", "templates"]

[dependencies]
lit = "^3"
"#;
        let (_, file) = read_file(Path::new("sofi.toml"), toml_text).unwrap();
        assert_eq!(file.build.url_prefix.as_deref(), Some("/assets/vendor"));
        assert_eq!(file.build.scan, ["src", "crates/pages/src", "templates"]);
    }

    #[test]
    fn absent_dependencies_require_a_registry_or_build_table() {
        let path = Path::new("sofi.toml");
        assert_eq!(
            read_file(path, "").unwrap_err().into_vec(),
            [Problem::File(Error::NoDependencies { path: path.into() })]
        );
        let (_, file) = read_file(path, "[build]\nurl-prefix = '/assets'\n").unwrap();
        assert!(file.dependencies.is_empty());
        assert_eq!(file.build.url_prefix.as_deref(), Some("/assets"));
    }

    #[test]
    fn build_errors_keep_their_order_between_registry_errors() {
        let text = r#"registry = "bad-default"
[build]
url-prefix = "/"
scan = ["/first", "src", "/last"]
[registries.other]
url = "bad-other"
scopes = ["invalid"]
"#;
        let problems = read_file(Path::new("sofi.toml"), text).unwrap_err().into_vec();
        assert_eq!(
            problems,
            [
                Problem::File(Error::RegistryUrl(
                    RegistryUrl::try_from("bad-default").unwrap_err()
                )),
                Problem::File(Error::InvalidUrlPrefix { prefix: "/".into() }),
                Problem::File(Error::InvalidBuildScan { pattern: "/first".into() }),
                Problem::File(Error::InvalidBuildScan { pattern: "/last".into() }),
                Problem::File(Error::RegistryScope {
                    name: "other".into(),
                    scope: "invalid".into()
                }),
                Problem::File(Error::RegistryUrl(RegistryUrl::try_from("bad-other").unwrap_err())),
            ]
        );
    }

    #[rstest]
    #[case::root("url-prefix = '/'", Error::InvalidUrlPrefix { prefix: "/".into() })]
    #[case::protocol_relative("url-prefix = '//evil.example/vendor'", Error::InvalidUrlPrefix { prefix: "//evil.example/vendor".into() })]
    #[case::dot_dot("url-prefix = '/a/../b'", Error::InvalidUrlPrefix { prefix: "/a/../b".into() })]
    #[case::percent("url-prefix = '/a/%2e%2e'", Error::InvalidUrlPrefix { prefix: "/a/%2e%2e".into() })]
    #[case::absolute_scan("scan = ['/src']", Error::InvalidBuildScan { pattern: "/src".into() })]
    fn build_errors_survive_without_dependencies(#[case] settings: &str, #[case] expected: Error) {
        let text = format!("[build]\n{settings}\n");
        let errors = read_file(Path::new("sofi.toml"), &text).unwrap_err().into_vec();
        assert_eq!(errors, [Problem::File(expected)]);
    }

    #[test]
    fn rejects_invalid_url_prefix_and_build_scan() {
        let bad_prefix = "[build]\nurl-prefix = \"relative\"\n[dependencies]\nlit = \"^3\"\n";
        let prefix_err = read_file(Path::new("sofi.toml"), bad_prefix).unwrap_err().into_vec();
        assert_eq!(prefix_err.len(), 1);
        assert_eq!(prefix_err[0].code(), Some("SOFI0240"));

        let credential_prefix = "[build]\nurl-prefix = \"https://user:secret-token@site/vendor\"\n[dependencies]\nlit = \"^3\"\n";
        let cred_err = read_file(Path::new("sofi.toml"), credential_prefix).unwrap_err().into_vec();
        assert_eq!(cred_err.len(), 1);
        assert!(!cred_err[0].to_string().contains("secret-token"));

        let bad_scan = "[build]\nscan = [\"\", \"/abs/src\"]\n[dependencies]\nlit = \"^3\"\n";
        let scan_err = read_file(Path::new("sofi.toml"), bad_scan).unwrap_err().into_vec();
        assert_eq!(scan_err.len(), 2);
        assert_eq!(scan_err[0].code(), Some("SOFI0210"));
    }

    #[test]
    fn lockfile_format_is_canonical_and_preserves_exact_versions() {
        let pins = pins_of(&[
            ("lit", "3.3.1+new", HASH_LIT),
            ("@acme/ui.kit", "1.1.0", HASH_NEW),
            ("kit", "1.0.0", HASH_KIT),
        ])
        .unwrap();
        let formatted = format_lockfile(&pins);
        assert_eq!(
            formatted,
            format!(
                "version = 1\n\n[pins]\n\"@acme/ui.kit\" = {{ version = \"1.1.0\", integrity = \"{HASH_NEW}\" }}\n\"kit\" = {{ version = \"1.0.0\", integrity = \"{HASH_KIT}\" }}\n\"lit\" = {{ version = \"3.3.1+new\", integrity = \"{HASH_LIT}\" }}\n"
            )
        );
        let parsed = read_lockfile(Path::new("sofi.lock"), &formatted).unwrap();
        assert_eq!(pins, parsed);
        assert_eq!(format_lockfile(&parsed), formatted);
    }

    #[rstest]
    #[case("")]
    #[case("[pins]\n")]
    #[case("version = 0\n[pins]\n")]
    #[case("version = 2\n[pins]\n")]
    #[case("version = '1'\n[pins]\n")]
    #[case("version = 1\n")]
    #[case("version = 1\n[dependencies]\n[pins]\n")]
    #[case("version = 1\n[pins]\nlit = { version = '1.0.0' }\n")]
    fn lockfile_requires_version_one_and_only_valid_pins(#[case] text: &str) {
        let path = Path::new("app/sofi.lock");
        let [issue]: [_; 1] = read_lockfile(path, text).unwrap_err().into_vec().try_into().unwrap();
        assert!(matches!(issue, Problem::File(Error::Toml { path: p, .. }) if p == path));
    }
}
