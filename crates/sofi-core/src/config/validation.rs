//! Decode standalone or embedded settings and accumulate problems before building entries.

use alloc::collections::BTreeMap;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use sofi_types::{
    cargo_toml::CargoToml,
    codegen::{Backend, CodegenSettings, Layout, Loader, RenameRule, TagGlob},
    import_base::ImportBase,
    package_name::{PackageName, PackageScope},
    pin::Pins,
    record::Record,
    registry_url::RegistryUrl,
    validated::{self, NonEmptyVec, Validated},
};

use crate::{
    config::{
        AssetPath, Assets, BuildConfig, Bundles, ConfigEntries, ConfigLocation, Dependency, Error,
        LibraryGeneration, LibraryOptions, Problem, Source, VendorConfig, checked_registry,
    },
    file::{self, File},
    registries::{Routes, TlsVerification},
};

/// The config in the file `path` with `text` read as a `T`; none when a
/// `Cargo.toml` has no table for it. The whole text is read, so an error
/// points into the real file.
fn parse_settings<T: serde::de::DeserializeOwned>(
    path: &Path,
    text: &str,
) -> Result<Option<T>, toml_edit::de::Error> {
    deserialize_table(ConfigLocation::from_path(path), toml_edit::de::Deserializer::parse(text)?)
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
    let has_sofi_metadata = parse_settings::<serde::de::IgnoredAny>(path, text)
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
    read_validated(path, text).map_err(NonEmptyVec::into_vec)
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLockfile {
    #[serde(default)]
    pins: Pins,
}

/// Reads the `[pins]` table from a `sofi.lock` file.
///
/// # Errors
///
/// Returns [`Problem::File`] with [`Error::Toml`] if `text` is not valid TOML,
/// contains fields other than `[pins]`, or has invalid pin entries.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use sofi_core::config::read_lockfile;
///
/// let pins = read_lockfile(Path::new("sofi.lock"), "").map_err(|p| format!("{p:?}"))?;
/// assert!(pins.is_empty());
/// # Ok::<(), String>(())
/// ```
pub fn read_lockfile(path: &Path, text: &str) -> Result<Pins, Vec<Problem>> {
    let toml_problem = |source| {
        vec![Problem::File(Error::Toml { path: path.to_path_buf(), source: Box::new(source) })]
    };
    let deserializer = toml_edit::de::Deserializer::parse(text).map_err(toml_problem)?;
    <RawLockfile as serde::Deserialize>::deserialize(deserializer)
        .map(|lockfile| lockfile.pins)
        .map_err(toml_problem)
}

pub(crate) fn read_validated(
    path: &Path,
    text: &str,
) -> Validated<(PathBuf, ConfigEntries), Problem> {
    validate_file(path, parse_settings(path, text))
}

// Only a TOML error needs the original text again: DocumentMut no longer carries spans.
#[cfg(feature = "cli")]
pub(in crate::config) fn read_document(
    path: &Path,
    location: ConfigLocation,
    doc: &toml_edit::DocumentMut,
    original: Option<&str>,
) -> Result<(PathBuf, ConfigEntries), Vec<Problem>> {
    let raw = deserialize_table(location, toml_edit::de::Deserializer::from(doc.clone()));
    let raw = raw.or_else(|_| match original {
        Some(text) => parse_settings(path, text),
        None => parse_settings(path, &doc.to_string()),
    });
    validate_file(path, raw).map_err(NonEmptyVec::into_vec)
}

/// `[dependencies]` decoded in TOML declaration order.
#[derive(Default)]
struct OrderedDependencies(Vec<(String, DependencyEntry)>);

struct OrderedDependenciesVisitor;

impl<'de> serde::de::Visitor<'de> for OrderedDependenciesVisitor {
    type Value = OrderedDependencies;

    fn expecting(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("a dependencies table")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut map: A,
    ) -> Result<OrderedDependencies, A::Error> {
        let entries =
            core::iter::from_fn(|| map.next_entry::<String, DependencyEntry>().transpose())
                .collect::<Result<Vec<_>, _>>()?;
        Ok(OrderedDependencies(entries))
    }
}

impl<'de> serde::Deserialize<'de> for OrderedDependencies {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(OrderedDependenciesVisitor)
    }
}

/// The config file as written, its entries not yet checked.
#[derive(Default, serde::Deserialize)]
#[serde(rename = "WrittenFile", deny_unknown_fields)]
struct RawConfig {
    registry: Option<String>,
    #[serde(default)]
    registries: BTreeMap<String, Record<RawRegistry>>,
    vendor: Option<Record<RawVendor>>,
    #[serde(default, deserialize_with = "sofi_types::record::named")]
    build: BuildConfig,
    // Absent is told apart from empty, for a clearer error.
    dependencies: Option<OrderedDependencies>,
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
    tls: TlsVerification,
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

    fn into_checked_entry(self, key: &str, order: usize) -> Validated<CheckedEntry, Error> {
        let name =
            key.parse::<PackageName>().map_err(|cause| NonEmptyVec::from(Error::from(cause)));
        let output_only_key = self.output_only_key();
        let registry = parse_entry_registry(&self, name.as_ref().ok());
        let source = Source::read(self.path, self.version.as_deref()).map_err(NonEmptyVec::from);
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
        let (((((name, source), settings), delivery), registry), import_base) = validated::zip(
            validated::zip(
                validated::zip(validated::zip(validated::zip(name, source), settings), delivery),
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
        Ok(CheckedEntry { order, name, dependency, delivery, registry })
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

// A registry or vendor table permits an implicit empty dependency map, even
// when the table's contents will fail validation.
struct ConfiguredFile {
    registry: Option<String>,
    registries: BTreeMap<String, Record<RawRegistry>>,
    vendor: Option<RawVendor>,
    build: BuildConfig,
    dependencies: Vec<(String, DependencyEntry)>,
    pins: Pins,
}

fn require_config(path: &Path, raw: RawConfig) -> Validated<ConfiguredFile, Problem> {
    let RawConfig { registry, registries, vendor, build, dependencies, pins } = raw;
    let dependencies = dependencies
        .map(|OrderedDependencies(entries)| entries)
        .or_else(|| {
            (registry.is_some() || !registries.is_empty() || vendor.is_some()).then(Vec::new)
        })
        .ok_or_else(|| {
            NonEmptyVec::from(Problem::File(Error::NoDependencies { path: path.to_path_buf() }))
        })?;
    let vendor = vendor.map(|Record(vendor)| vendor);
    Ok(ConfiguredFile { registry, registries, vendor, build, dependencies, pins })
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
    let ConfiguredFile { registry, registries, vendor, build, dependencies: raw_deps, pins } =
        require_config(path, raw_config.unwrap_or_default())?;
    let vendor = parse_vendor(vendor);
    // Validate in alphabetical key order for stable error reporting, then restore TOML declaration order.
    let sorted_deps: BTreeMap<String, (usize, DependencyEntry)> =
        raw_deps.into_iter().enumerate().map(|(order, (name, raw))| (name, (order, raw))).collect();
    let parsed_entries =
        validated::collect(sorted_deps.into_iter().map(|(name, (order, DependencyEntry(raw)))| {
            parse_dependency(path, &name, raw, order)
        }))
        .map(|mut entries| {
            entries.sort_by_key(|entry| entry.order);
            entries
        });
    let default = registry
        .as_deref()
        .map(RegistryUrl::try_from)
        .transpose()
        .map_err(|error| NonEmptyVec::from(Problem::File(Error::RegistryUrl(error))));
    let parsed_named = validated::collect(
        registries.into_iter().map(|(name, Record(raw))| parse_named_registry(name, raw)),
    );
    let named_with_tls = parsed_named
        .and_then(|named| tls_policies_by_url(&named).map(|strict_ssl| (named, strict_ssl)));
    let entries_and_routes = validated::zip(parsed_entries, named_with_tls).and_then(
        |(checked_entries, (named, strict_ssl))| {
            let named_map: BTreeMap<String, RegistryUrl> =
                named.iter().map(|entry| (entry.name.clone(), entry.url.clone())).collect();
            let named_urls = (!named_map.is_empty()).then(|| alloc::sync::Arc::new(named_map));
            scope_routes(path, &checked_entries, &named)
                .map(|scopes| (checked_entries, scopes, strict_ssl, named_urls))
        },
    );
    let ((default, vendor), (checked_entries, scopes, strict_ssl, named)) =
        validated::zip(validated::zip(default, vendor), entries_and_routes)?;
    let routes = Routes { default, scopes, strict_ssl, named };
    let roots = checked_entries.iter().map(|entry| entry.name.clone()).collect();
    let dependency_order = checked_entries.iter().map(|entry| entry.name.clone()).collect();
    let (dependencies, assets, files) = checked_entries
        .into_iter()
        .fold((BTreeMap::new(), Assets::new(), BTreeMap::new()), collect_checked_entry);
    let bundles = Bundles { files, roots, minify_css: build.minify_css, budget: build.budget };
    let file = ConfigEntries {
        build,
        bundles,
        routes,
        vendor,
        dependencies,
        dependency_order,
        assets,
        pins,
    };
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
        validated::zip(validated::zip(dir_ok, prefix_ok), scan_ok)?;
    Ok(Some(VendorConfig {
        dir: validated_dir,
        url_prefix: validated_prefix,
        used,
        bundle,
        scan: validated_scan,
    }))
}

fn validate_vendor_scan(patterns: Vec<String>) -> Validated<Vec<String>, Problem> {
    validated::collect(patterns.into_iter().map(validate_scan_pattern))
}

fn validate_scan_pattern(pattern: String) -> Validated<String, Problem> {
    if pattern.trim().is_empty()
        || pattern.starts_with(['/', '\\'])
        || Path::new(&pattern).is_absolute()
    {
        return Err(NonEmptyVec::from(Problem::File(Error::InvalidVendorScan { pattern })));
    }
    Ok(pattern)
}

type CheckedMaps = (BTreeMap<PackageName, Dependency>, Assets, BTreeMap<PackageName, AssetPath>);

fn collect_checked_entry(
    (mut dependencies, mut assets, mut files): CheckedMaps,
    entry: CheckedEntry,
) -> CheckedMaps {
    let name = entry.name;
    let paths = match entry.delivery {
        PackageDelivery::Standard { assets: list } => list,
        PackageDelivery::Bundled { bundle, source_map } => {
            files.entry(name.clone()).or_insert(bundle.0);
            source_map.into_iter().collect()
        }
    };
    if !paths.is_empty() {
        assets.entry(name.clone()).or_insert(paths);
    }
    dependencies.entry(name).or_insert(entry.dependency);
    (dependencies, assets, files)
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
    order: usize,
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
        let registry = entry.registry.as_ref()?;
        Some((entry.name.as_str(), entry.name.scope()?, registry))
    });
    let (routes, problems) = inline.chain(declared).fold(
        (BTreeMap::new(), Vec::new()),
        |(mut routes, problems), (name, scope, registry)| {
            let first = routes.entry(scope.to_owned()).or_insert_with(|| registry.clone());
            let conflict = (first != registry).then(|| Problem::Entry {
                path: path.to_path_buf(),
                name: name.to_owned(),
                cause: Error::RegistryConflict { scope: scope.to_owned() },
            });
            (routes, problems.into_iter().chain(conflict).collect())
        },
    );
    match NonEmptyVec::try_from_iter(problems) {
        None => Ok(routes),
        Some(problems) => Err(problems),
    }
}

fn parse_registry_scope(name: &str, scope: String) -> Validated<PackageScope, Problem> {
    scope.parse::<PackageScope>().map_err(|_| {
        NonEmptyVec::from(Problem::File(Error::RegistryScope { name: name.to_owned(), scope }))
    })
}

fn parse_named_registry(name: String, raw: RawRegistry) -> Validated<NamedRegistry, Problem> {
    let scopes =
        validated::collect(raw.scopes.into_iter().map(|scope| parse_registry_scope(&name, scope)));
    let url = RegistryUrl::try_from(raw.url.as_str())
        .map_err(|error| NonEmptyVec::from(Problem::File(Error::RegistryUrl(error))));
    let (scopes, url) = validated::zip(scopes, url)?;
    let tls = match raw.strict_ssl {
        Some(false) => TlsVerification::Relaxed,
        Some(true) | None => TlsVerification::Required,
    };
    Ok(NamedRegistry { name, url, scopes, tls })
}

fn tls_policies_by_url(
    named: &[NamedRegistry],
) -> Validated<BTreeMap<RegistryUrl, TlsVerification>, Problem> {
    let (policies, problems) =
        named.iter().fold((BTreeMap::new(), Vec::new()), |(mut policies, problems), entry| {
            let first = policies.entry(entry.url.clone()).or_insert(entry.tls);
            let conflict = (*first != entry.tls)
                .then(|| Error::RegistryTlsConflict {
                    name: entry.name.clone(),
                    url: entry.url.clone(),
                })
                .map(Problem::File);
            (policies, problems.into_iter().chain(conflict).collect())
        });
    match NonEmptyVec::try_from_iter(problems) {
        None => Ok(policies),
        Some(problems) => Err(problems),
    }
}

// A written version still calls for URL validation when Source::read rejects
// the range or the simultaneous presence of a path.
fn parse_entry_registry(
    raw: &RawDependency,
    name: Option<&PackageName>,
) -> Validated<Option<RegistryUrl>, Error> {
    match (raw.registry.as_deref(), &raw.version, name) {
        (None, _, _) => Ok(None),
        (Some(_), None, _) => Err(Error::RegistryWithoutScope),
        (Some(url), Some(_), Some(pkg)) => checked_registry(pkg, url).map(Some),
        (Some(url), Some(_), None) => {
            RegistryUrl::try_from(url).map(|_| None).map_err(Error::RegistryUrl)
        }
    }
    .map_err(NonEmptyVec::from)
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
    let ((), min_js) = validated::zip(settings, bundle_path)?;
    let source_map = assets.into_iter().next();
    Ok(PackageDelivery::Bundled { bundle: min_js, source_map })
}

fn parse_dependency(
    path: &Path,
    key: &str,
    raw: RawDependency,
    order: usize,
) -> Validated<CheckedEntry, Problem> {
    raw.into_checked_entry(key, order).map_err(|errors| {
        errors.map(|cause| Problem::Entry { path: path.to_path_buf(), name: key.to_owned(), cause })
    })
}
