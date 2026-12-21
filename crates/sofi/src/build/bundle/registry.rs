//! Package directory metadata and browser specifier resolution for ESM bundling.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::build::bundle::BundleError;
use crate::{
    PackageId, PackageName,
    packages::exports::{ResolverFs, is_relative_or_internal, split_bare},
};
use oxc_resolver::{EnforceExtension, ResolveOptions, ResolverGeneric};
use sofi_core::exports::{BROWSER, browser_entry, export_target};

/// A resolved ESM package directory (canonicalized when available on disk).
#[derive(Debug, Clone)]
pub(in crate::build) struct RegisteredPackage {
    pub(crate) root: PathBuf,
    pub(crate) canonical: PathBuf,
    name: Option<String>,
    entry: String,
    exports: Option<serde_json::Value>,
    native_exports: bool,
}

impl RegisteredPackage {
    pub(in crate::build) fn resolved(
        root: &Path,
        manifest: &sofi_core::package_json::PackageJson,
    ) -> Self {
        Self {
            root: root.into(),
            canonical: canonicalize_or_keep(root),
            name: manifest.name.as_ref().map(ToString::to_string),
            entry: manifest.browser_entry(),
            native_exports: manifest.exports.as_ref().is_some_and(native_exports),
            exports: manifest.exports.clone(),
        }
    }
}

/// Maps package names (`@scope/pkg` or `pkg`) to their package directories on disk.
#[derive(Debug, Clone)]
pub struct PackageRegistry {
    pub(in crate::build::bundle) by_name: BTreeMap<PackageName, RegisteredPackage>,
    pub(in crate::build::bundle) locked_entries: Option<BTreeMap<String, PathBuf>>,
}

impl PackageRegistry {
    /// Builds a package registry from cached packages and local path library roots.
    ///
    /// # Errors
    /// Returns an error for an invalid local package name or a package manifest over 64 MiB.
    pub fn new(
        cached: &[(PackageId, PathBuf)],
        libraries: &[PathBuf],
    ) -> Result<Self, BundleError> {
        build_registry(cached, libraries)
    }

    /// Resolves a bare module specifier (e.g. `@shoelace-style/shoelace/dist/components/button/button.js`
    /// or `lit/decorators.js`) using the registered packages and `oxc_resolver`.
    pub(in crate::build::bundle) fn resolve_bare(
        &self,
        resolver: &BrowserResolver,
        specifier: &str,
    ) -> Result<Option<PathBuf>, BundleError> {
        resolve_bare_in(&self.by_name, resolver, specifier)
    }

    /// Resolves an import specifier encountered inside `importer_file`.
    pub(in crate::build::bundle) fn resolve_from_file(
        &self,
        resolver: &BrowserResolver,
        importer_file: &Path,
        specifier: &str,
    ) -> Result<Option<PathBuf>, BundleError> {
        resolve_from_file_in(&self.by_name, resolver, importer_file, specifier)
    }

    pub(in crate::build::bundle) fn package_relative(
        &self,
        route: Option<&PackageName>,
        file: &Path,
    ) -> Option<(PathBuf, PathBuf)> {
        let pkg = route
            .and_then(|name| self.by_name.get(name))
            .or_else(|| owning_package(&self.by_name, file))?;
        let rel = file.strip_prefix(&pkg.canonical).ok()?;
        Some((pkg.root.clone(), rel.to_path_buf()))
    }
}

pub(in crate::build) fn preloaded(
    cached: Vec<(PackageId, PathBuf)>,
    mut by_name: BTreeMap<PackageName, RegisteredPackage>,
    entry_files: BTreeMap<String, PathBuf>,
) -> Result<PackageRegistry, BundleError> {
    // Pins are unique by name. Never reopen a configured package through the cache.
    for (id, root) in cached {
        load_transitive(by_name.entry(id.name), &root)?;
    }
    Ok(PackageRegistry { by_name, locked_entries: Some(entry_files) })
}

fn load_transitive(
    entry: std::collections::btree_map::Entry<'_, PackageName, RegisteredPackage>,
    root: &Path,
) -> Result<(), BundleError> {
    if let std::collections::btree_map::Entry::Vacant(slot) = entry {
        slot.insert(load_package_dir(root)?);
    }
    Ok(())
}

fn build_registry(
    cached: &[(PackageId, PathBuf)],
    libraries: &[PathBuf],
) -> Result<PackageRegistry, BundleError> {
    let cached_entries = cached.iter().filter_map(|(id, root)| {
        read_package_dir(root).map(|dir| dir.map(|dir| (id.name.clone(), dir))).transpose()
    });
    let lib_entries = libraries.iter().filter_map(|root| read_library_entry(root).transpose());
    let by_name = cached_entries.chain(lib_entries).collect::<Result<_, BundleError>>()?;
    Ok(PackageRegistry { by_name, locked_entries: None })
}

fn read_library_entry(
    root: &Path,
) -> Result<Option<(PackageName, RegisteredPackage)>, BundleError> {
    let Some(entry) = read_package_dir(root)? else {
        return Ok(None);
    };
    let Some(raw_name) = entry.name.as_deref() else {
        return Ok(None);
    };
    let name = raw_name.parse().map_err(|source| invalid_name(root, source))?;
    Ok(Some((name, entry)))
}

fn invalid_name(root: &Path, mut source: sofi_types::range::ParseError) -> BundleError {
    // ParseError retains the refused input even when its Display redacts it.
    if let sofi_types::range::ParseError::PackageName { text } = &mut source
        && (text.contains(':') || text.contains("//"))
    {
        *text = "<redacted URL>".into();
    }
    BundleError::InvalidPackageName { path: root.join("package.json"), source }
}

fn resolve_bare_in(
    by_name: &BTreeMap<PackageName, RegisteredPackage>,
    resolver: &BrowserResolver,
    specifier: &str,
) -> Result<Option<PathBuf>, BundleError> {
    let (name, tail) = split_bare(specifier);
    let Some(pkg) = by_name.get(name) else { return Ok(None) };
    // Root entries share sofi's explicit module/main/index fallback with import maps.
    if tail.is_empty() || tail == "/" {
        return resolve_under_package(&resolver.local, pkg, &format!("./{}", pkg.entry)).map(Some);
    }
    // A self-reference uses the pinned package's own exports. An absolute
    // root alias here would make private files directly importable.
    if pkg.native_exports
        && pkg.name.as_deref() == Some(name)
        && tail.strip_prefix('/').is_some_and(sofi_types::exports::safe_url_path)
    {
        return resolve_under_package(&resolver.local, pkg, specifier).map(Some);
    }
    if let Some(aliases) = &resolver.aliases
        && alias_root(name, pkg).is_some()
    {
        return resolve_under_package(aliases, pkg, specifier).map(Some);
    }
    let dotted = format!(".{tail}");
    let target = match &pkg.exports {
        Some(exports) => export_target(exports, &dotted, BROWSER),
        None => Some(dotted),
    }
    .ok_or_else(|| {
        BundleError::Resolve(format!(
            "package `{name}` has no browser export matching `{specifier}`"
        ))
    })?;
    resolve_under_package(&resolver.local, pkg, &target).map(Some)
}

fn resolve_from_file_in(
    by_name: &BTreeMap<PackageName, RegisteredPackage>,
    resolver: &BrowserResolver,
    importer_file: &Path,
    specifier: &str,
) -> Result<Option<PathBuf>, BundleError> {
    if specifier.starts_with('/') || is_relative_or_internal(specifier) {
        return resolve_local_file(by_name, &resolver.local, importer_file, specifier).map(Some);
    }
    if is_external_url(specifier) {
        return Ok(None);
    }
    resolve_bare_in(by_name, resolver, specifier)
}

fn resolve_local_file(
    by_name: &BTreeMap<PackageName, RegisteredPackage>,
    resolver: &Resolver,
    importer_file: &Path,
    specifier: &str,
) -> Result<PathBuf, BundleError> {
    let owner = owning_package(by_name, &canonicalize_or_keep(importer_file)).ok_or_else(|| {
        BundleError::Resolve(format!(
            "cannot resolve `{specifier}` from {} outside registered packages",
            importer_file.display()
        ))
    })?;
    let resolution = resolver.resolve_file(importer_file, specifier).map_err(|err| {
        BundleError::Resolve(format!(
            "cannot resolve `{specifier}` from {}: {err}",
            importer_file.display()
        ))
    })?;
    let full_path = canonicalize_or_keep(&resolution.full_path());
    if !full_path.starts_with(&owner.canonical) {
        return Err(BundleError::Resolve(format!(
            "resolved path {} escapes package directory {}",
            full_path.display(),
            owner.root.display()
        )));
    }
    Ok(full_path)
}

fn owning_package<'a>(
    by_name: &'a BTreeMap<PackageName, RegisteredPackage>,
    file: &Path,
) -> Option<&'a RegisteredPackage> {
    by_name
        .values()
        .filter(|pkg| file.starts_with(&pkg.canonical))
        .max_by_key(|pkg| pkg.canonical.components().count())
}

type Resolver = ResolverGeneric<ResolverFs>;

pub(in crate::build::bundle) struct BrowserResolver {
    pub(in crate::build::bundle) oversized: std::sync::mpsc::Receiver<PathBuf>,
    local: Resolver,
    aliases: Option<Resolver>,
}

// Alias values are specifier strings, not OS paths. Keep unusual paths and
// wildcard package names on the relative resolver, without lossy conversion.
fn alias_root<'a>(name: &str, pkg: &'a RegisteredPackage) -> Option<&'a str> {
    let root = pkg.canonical.to_str()?;
    (pkg.exports.is_none()
        && pkg.canonical.is_absolute()
        && !name.contains('*')
        && !root.contains(['?', '#', '*']))
    .then_some(root)
}

pub(in crate::build::bundle) fn registry_resolver(registry: &PackageRegistry) -> BrowserResolver {
    let base = browser_resolver();
    let alias = registry
        .by_name
        .iter()
        .filter_map(|(name, pkg)| {
            let root = alias_root(name.as_str(), pkg)?;
            Some((name.to_string(), vec![root.into()]))
        })
        .collect::<Vec<_>>();
    let aliases = (!alias.is_empty()).then(|| {
        base.local.clone_with_options(ResolveOptions { alias, ..base.local.options().clone() })
    });
    BrowserResolver { aliases, ..base }
}

pub(in crate::build::bundle) fn browser_resolver() -> BrowserResolver {
    let (fs, oversized) = ResolverFs::reporting();
    let local = Resolver::new_with_file_system(
        fs,
        ResolveOptions {
            condition_names: vec!["browser".to_owned(), "import".to_owned(), "default".to_owned()],
            extensions: vec![".js".to_owned(), ".mjs".to_owned(), ".json".to_owned()],
            main_fields: vec!["browser".to_owned(), "module".to_owned(), "main".to_owned()],
            exports_fields: vec![vec!["exports".to_owned()]],
            imports_fields: vec![vec!["imports".to_owned()]],
            modules: Vec::new(),
            node_path: false,
            enforce_extension: EnforceExtension::Disabled,
            ..ResolveOptions::default()
        },
    );
    BrowserResolver { oversized, local, aliases: None }
}

fn read_package_dir(root: &Path) -> Result<Option<RegisteredPackage>, BundleError> {
    // Discovery skips unusable manifests, but the size limit always applies.
    match load_package_dir(root) {
        Err(BundleError::Io { path, source })
            if source.kind() == std::io::ErrorKind::FileTooLarge =>
        {
            Err(BundleError::Io { path, source })
        }
        result => Ok(result.ok()),
    }
}

fn load_package_dir(root: &Path) -> Result<RegisteredPackage, BundleError> {
    let path = root.join("package.json");
    let read = crate::files::read::text_bytes(&path)
        .map_err(|source| BundleError::Io { path: path.clone(), source })?;
    let mut json: serde_json::Value = serde_json::from_slice(&read)
        .map_err(|source| BundleError::PackageManifest { path, source })?;
    Ok(RegisteredPackage {
        root: root.into(),
        canonical: canonicalize_or_keep(root),
        name: json.get("name").and_then(serde_json::Value::as_str).map(str::to_owned),
        entry: browser_entry(&json),
        native_exports: json.get("exports").is_some_and(native_exports),
        exports: json.get_mut("exports").map(serde_json::Value::take),
    })
}

// Keep legacy folder mappings, arrays and encoded targets on sofi's rules.
// Oxc 11.25 also continues to the next condition after a nested null.
fn native_exports(value: &serde_json::Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    map.iter().all(|(key, target)| {
        (key == "." || key.starts_with("./"))
            && !key.ends_with('/')
            // Oxc skips suffix patterns with empty captures, possibly falling
            // through a more specific null mapping to a broader public one.
            && !key.trim_end_matches('*').contains('*')
            && (target.is_null() || native_target(target))
    })
}

fn native_target(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::String(path) => {
            sofi_types::exports::is_package_target(path) && !path.contains(['%', '?', '#', '\\'])
        }
        Value::Object(map) => map.values().all(native_target),
        Value::Null | Value::Array(_) | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn resolve_under_package(
    resolver: &Resolver,
    pkg: &RegisteredPackage,
    target: &str,
) -> Result<PathBuf, BundleError> {
    let resolution = resolver.resolve(&pkg.root, target).map_err(|err| {
        BundleError::Resolve(format!(
            "cannot resolve `{target}` inside {}: {err}",
            pkg.root.display()
        ))
    })?;
    let full_path = canonicalize_or_keep(&resolution.full_path());
    if !full_path.starts_with(&pkg.canonical) {
        return Err(BundleError::Resolve(format!(
            "resolved path {} escapes package directory {}",
            full_path.display(),
            pkg.root.display()
        )));
    }
    Ok(full_path)
}

fn is_external_url(specifier: &str) -> bool {
    specifier.starts_with("http://")
        || specifier.starts_with("https://")
        || specifier.starts_with("data:")
}

/// Returns the canonical path if present, or the supplied path otherwise.
#[must_use]
pub(crate) fn canonicalize_or_keep(path: &Path) -> PathBuf {
    sofi_fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
