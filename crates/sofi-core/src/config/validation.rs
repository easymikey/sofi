//! Decode standalone settings and accumulate problems before building entries.

use alloc::collections::BTreeMap;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use sofi_types::{
    codegen::TagGlob,
    package_name::{PackageName, PackageScope},
    pin::{Lockfile, Pins},
    record::Record,
    registry_url::RegistryUrl,
    validated::{self, NonEmptyVec, Validated},
};

use crate::{
    config::{
        AssetPath, Assets, BuildConfig, Bundles, ConfigEntries, Dependency, Error, LibraryOptions,
        Problem, Source, checked_registry,
    },
    registries::{Routes, TlsVerification},
};

/// Reads standalone settings and returns the directory their paths are relative to.
///
/// # Errors
///
/// Rejects reserved filenames, inline pins, invalid TOML, missing settings and invalid entries.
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
pub fn read_file(path: &Path, text: &str) -> Validated<(PathBuf, ConfigEntries), Problem> {
    crate::config::check_path(path).map_err(Problem::File)?;
    validate_file(path, toml::from_str(text))
}

/// Reads the `[pins]` table from a `sofi.lock` file.
///
/// # Errors
///
/// Returns [`Problem::File`] with [`Error::Toml`] if `text` is not valid TOML,
/// lacks `version = 1` or `[pins]`, or contains invalid pins or unknown fields.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use sofi_core::config::read_lockfile;
///
/// let pins = read_lockfile(Path::new("sofi.lock"), "version = 1\n[pins]\n").map_err(|p| format!("{p:?}"))?;
/// assert!(pins.is_empty());
/// # Ok::<(), String>(())
/// ```
pub fn read_lockfile(path: &Path, text: &str) -> Validated<Pins, Problem> {
    toml::from_str::<Lockfile>(text)
        .map(|lock| lock.pins)
        .map_err(|source| toml_problem(path, source))
}

fn toml_problem(path: &Path, source: toml::de::Error) -> NonEmptyVec<Problem> {
    Problem::File(Error::Toml { path: path.to_owned(), source: Box::new(source) }).into()
}

/// Validates standalone settings, allowing a new project with no dependencies yet.
///
/// # Errors
/// Rejects invalid entries, reserved filenames and inline pins.
///
/// # Examples
/// ```
/// let (_, file) = sofi_core::config::read_validated("sofi.toml".as_ref(), "").map_err(|e| format!("{e:?}"))?;
/// assert!(file.dependencies.is_empty());
/// # Ok::<(), String>(())
/// ```
#[cfg(feature = "cli")]
pub fn read_validated(path: &Path, text: &str) -> Validated<(PathBuf, ConfigEntries), Problem> {
    crate::config::check_path(path).map_err(Problem::File)?;
    let raw = toml::from_str::<RawConfig>(text).map(|mut raw| {
        raw.dependencies.get_or_insert_default();
        raw
    });
    validate_file(path, raw)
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
        let mut entries: Vec<(toml::Spanned<String>, DependencyEntry)> =
            core::iter::from_fn(|| map.next_entry().transpose()).collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|(key, _)| key.span().start);
        Ok(OrderedDependencies(
            entries.into_iter().map(|(key, value)| (key.into_inner(), value)).collect(),
        ))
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
    #[serde(default, deserialize_with = "sofi_types::record::named")]
    build: BuildConfig,
    // Absent is told apart from empty, for a clearer error.
    dependencies: Option<OrderedDependencies>,
    pins: Option<serde::de::IgnoredAny>,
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
    types: Option<PathBuf>,
    only: Vec<TagGlob>,
    except: Vec<TagGlob>,
    #[serde(rename = "strip-prefix")]
    strip_prefix: Option<String>,
    tokens: Vec<PathBuf>,
}

impl RawDependency {
    fn into_checked_entry(self, key: &str, order: usize) -> Validated<CheckedEntry, Error> {
        let name =
            key.parse::<PackageName>().map_err(|cause| NonEmptyVec::from(Error::from(cause)));
        let registry = parse_entry_registry(&self, name.as_ref().ok());
        let source = Source::read(self.path, self.version.as_deref()).map_err(NonEmptyVec::from);
        let delivery = parse_delivery(self.bundle, self.assets);
        let options = LibraryOptions {
            types: self.types,
            only: self.only,
            except: self.except,
            strip_prefix: self.strip_prefix,
            tokens: self.tokens,
        };
        let (((name, source), delivery), registry) =
            validated::zip(validated::zip(validated::zip(name, source), delivery), registry)?;
        let dependency = Dependency { source, options };
        Ok(CheckedEntry { order, name, dependency, delivery, registry })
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

// A registry or non-default build table permits an implicit empty dependency
// map, even when the table's contents will fail validation.
struct ConfiguredFile {
    registry: Option<String>,
    registries: BTreeMap<String, Record<RawRegistry>>,
    build: BuildConfig,
    dependencies: Vec<(String, DependencyEntry)>,
}

fn require_config(path: &Path, raw: RawConfig) -> Validated<ConfiguredFile, Problem> {
    let RawConfig { registry, registries, build, dependencies, pins } = raw;
    crate::config::reject_inline_pins(path, pins.is_some()).map_err(Problem::File)?;
    let dependencies = dependencies
        .map(|OrderedDependencies(entries)| entries)
        .or_else(|| {
            (registry.is_some() || !registries.is_empty() || build != BuildConfig::default())
                .then(Vec::new)
        })
        .ok_or_else(|| {
            NonEmptyVec::from(Problem::File(Error::NoDependencies { path: path.to_path_buf() }))
        })?;
    Ok(ConfiguredFile { registry, registries, build, dependencies })
}

fn validate_file(
    path: &Path,
    parsed: Result<RawConfig, toml::de::Error>,
) -> Validated<(PathBuf, ConfigEntries), Problem> {
    let raw_config = parsed.map_err(|source| toml_problem(path, source))?;
    let ConfiguredFile { registry, registries, build, dependencies: raw_deps } =
        require_config(path, raw_config)?;
    let build = validate_build(build);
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
    let ((default, build), (checked_entries, scopes, strict_ssl, named)) =
        validated::zip(validated::zip(default, build), entries_and_routes)?;
    let routes = Routes { default, scopes, strict_ssl, named };
    let dependency_order = checked_entries.iter().map(|entry| entry.name.clone()).collect();
    let (dependencies, assets, files) = checked_entries
        .into_iter()
        .fold((BTreeMap::new(), Assets::new(), BTreeMap::new()), collect_checked_entry);
    let bundles = Bundles { files, minify_css: build.minify_css, budget: build.budget };
    let file = ConfigEntries {
        build,
        bundles,
        routes,
        dependencies,
        dependency_order,
        assets,
        pins: Pins::default(),
    };
    Ok((path.parent().map(Path::to_path_buf).unwrap_or_default(), file))
}

fn validate_build(build: BuildConfig) -> Validated<BuildConfig, Problem> {
    let BuildConfig { minify_css, budget, module, url_prefix, scan, data_attributes } = build;
    let url_prefix = url_prefix.map(validate_url_prefix).transpose();
    let scan = validated::collect(scan.into_iter().map(validate_scan_pattern));
    let (url_prefix, scan) = validated::zip(url_prefix, scan)?;
    Ok(BuildConfig { minify_css, budget, module, url_prefix, scan, data_attributes })
}

fn validate_url_prefix(prefix: String) -> Validated<String, Problem> {
    let kept = prefix.trim_end_matches('/');
    if prefix.starts_with('/')
        && !prefix.starts_with("//")
        && !kept.is_empty()
        && safe_mount_path(kept)
    {
        Ok(kept.to_owned())
    } else {
        Err(NonEmptyVec::from(Problem::File(Error::InvalidUrlPrefix { prefix })))
    }
}

fn safe_mount_path(path: &str) -> bool {
    !path.bytes().any(|b| b <= b' ' || b >= 0x7f || matches!(b, b'?' | b'#' | b'\\' | b'%'))
        && !path.split('/').any(|seg| matches!(seg, "." | ".."))
}

fn validate_scan_pattern(pattern: String) -> Validated<String, Problem> {
    if pattern.trim().is_empty()
        || pattern.starts_with(['/', '\\'])
        || Path::new(&pattern).is_absolute()
    {
        return Err(NonEmptyVec::from(Problem::File(Error::InvalidBuildScan { pattern })));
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
    let mut routes = BTreeMap::new();
    let problems = inline.chain(declared).filter_map(|(name, scope, registry)| {
        let first = routes.entry(scope.to_owned()).or_insert_with(|| registry.clone());
        (first != registry).then(|| Problem::Entry {
            path: path.to_path_buf(),
            name: name.to_owned(),
            cause: Error::RegistryConflict { scope: scope.to_owned() },
        })
    });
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
    let mut policies = BTreeMap::new();
    let problems = named.iter().filter_map(|entry| {
        let first = policies.entry(entry.url.clone()).or_insert(entry.tls);
        (*first != entry.tls)
            .then(|| Error::RegistryTlsConflict {
                name: entry.name.clone(),
                url: entry.url.clone(),
            })
            .map(Problem::File)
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
    assets: Vec<AssetPath>,
) -> Validated<PackageDelivery, Error> {
    let Some(bundle) = bundle else {
        return Ok(PackageDelivery::Standard { assets });
    };
    let settings_ok = match assets.as_slice() {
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
