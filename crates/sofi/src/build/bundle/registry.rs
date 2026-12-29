//! Package directory metadata and browser specifier resolution for ESM bundling.

use std::{
    cell::OnceCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use oxc_resolver::{EnforceExtension, ResolveOptions, ResolverGeneric};
use sofi_types::{
    exports::{BROWSER, ExportNode, export_target},
    package_json::{PackageJson, SideEffects},
    package_name::{PackageId, PackageName},
};

use crate::{
    build::bundle::error::BundleError,
    packages::exports::{
        ManifestCache, PackageSource, ResolutionFields, ResolverFs, is_relative_or_internal,
        split_bare,
    },
};

/// A resolved ESM package directory (canonicalized when available on disk).
#[derive(Debug, Clone)]
pub(in crate::build) struct RegisteredPackage {
    pub(crate) root: PathBuf,
    pub(crate) canonical: PathBuf,
    pub(in crate::build) source: Arc<PackageSource>,
    entry: String,
    native: bool,
}

impl RegisteredPackage {
    fn manifests(&self) -> impl Iterator<Item = (PathBuf, Arc<PackageSource>)> {
        std::iter::once(&self.root)
            .chain((self.canonical != self.root).then_some(&self.canonical))
            .map(|root| (root.join("package.json"), Arc::clone(&self.source)))
    }

    pub(in crate::build) fn resolved(root: &Path, manifest: PackageJson, bytes: Vec<u8>) -> Self {
        Self {
            root: root.into(),
            canonical: canonicalize_or_keep(root),
            entry: manifest.browser_entry(),
            native: manifest.exports.as_ref().is_some_and(native_exports),
            source: Arc::new(PackageSource { manifest, bytes }),
        }
    }
}

/// Maps package names (`@scope/pkg` or `pkg`) to their package directories on disk.
#[derive(Debug, Clone)]
pub struct PackageRegistry {
    pub(in crate::build::bundle) by_name: BTreeMap<PackageName, RegisteredPackage>,
    pub(in crate::build::bundle) locked_entries: Option<BTreeMap<String, PathBuf>>,
    pub(crate) manifests: ManifestCache,
}

impl PackageRegistry {
    fn from_packages(
        by_name: BTreeMap<PackageName, RegisteredPackage>,
        locked_entries: Option<BTreeMap<String, PathBuf>>,
    ) -> Self {
        let manifests = by_name.values().flat_map(RegisteredPackage::manifests).collect();
        Self { by_name, locked_entries, manifests: Arc::new(manifests) }
    }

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

    /// Returns the manifest used for resolution at a registered package root.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi::build::bundle::PackageRegistry;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let registry = PackageRegistry::new(&[], &[])?;
    /// assert!(registry.manifest(std::path::Path::new("unknown")).is_none());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn manifest(&self, root: &Path) -> Option<&PackageJson> {
        self.manifests.get(&root.join("package.json")).map(|source| &source.manifest)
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

    pub(in crate::build::bundle) fn importer(&self, file: PathBuf) -> Importer<'_> {
        Importer { registry: self, file, owner: OnceCell::new() }
    }

    #[cfg(test)]
    pub(in crate::build::bundle) fn resolve_from_file(
        &self,
        resolver: &BrowserResolver,
        importer_file: &Path,
        specifier: &str,
    ) -> Result<Option<PathBuf>, BundleError> {
        resolve_import(&self.importer(importer_file.to_owned()), resolver, specifier)
    }

    pub(in crate::build::bundle) fn is_package_side_effect_free(
        &self,
        canonical_file: &Path,
    ) -> bool {
        package_side_effect_free(&self.by_name, canonical_file)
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
    Ok(PackageRegistry::from_packages(by_name, Some(entry_files)))
}

fn load_transitive(
    entry: std::collections::btree_map::Entry<'_, PackageName, RegisteredPackage>,
    root: &Path,
) -> Result<(), BundleError> {
    if let std::collections::btree_map::Entry::Vacant(slot) = entry {
        slot.insert(load_package_dir(root, false)?);
    }
    Ok(())
}

fn build_registry(
    cached: &[(PackageId, PathBuf)],
    libraries: &[PathBuf],
) -> Result<PackageRegistry, BundleError> {
    let cached_entries = cached.iter().filter_map(|(id, root)| {
        read_package_dir(root, false).map(|dir| dir.map(|dir| (id.name.clone(), dir))).transpose()
    });
    let lib_entries = libraries.iter().filter_map(|root| read_library_entry(root).transpose());
    let by_name = cached_entries.chain(lib_entries).collect::<Result<_, BundleError>>()?;
    Ok(PackageRegistry::from_packages(by_name, None))
}

fn read_library_entry(
    root: &Path,
) -> Result<Option<(PackageName, RegisteredPackage)>, BundleError> {
    Ok(read_package_dir(root, true)?
        .and_then(|entry| Some((entry.source.manifest.name.clone()?, entry))))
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
    // Root entries use the explicit module/main/index fallback.
    if tail.is_empty() || tail == "/" {
        return resolve_under_package(&resolver.local, pkg, &format!("./{}", pkg.entry)).map(Some);
    }
    // A self-reference uses the pinned package's own exports. An absolute
    // root alias here would make private files directly importable.
    if pkg.native
        && pkg.source.manifest.name.as_ref().map(PackageName::as_str) == Some(name)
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
    let target = match &pkg.source.manifest.exports {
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

// A relative import can enter a nested package without changing the vendor URL.
// Find the physical owner independently, only on the first local edge of this file.
pub(in crate::build::bundle) struct Importer<'r> {
    registry: &'r PackageRegistry,
    file: PathBuf,
    owner: OnceCell<Option<&'r RegisteredPackage>>,
}

impl Importer<'_> {
    pub(in crate::build::bundle) fn into_path(self) -> PathBuf {
        self.file
    }
}

pub(in crate::build::bundle) fn resolve_import(
    importer: &Importer<'_>,
    resolver: &BrowserResolver,
    specifier: &str,
) -> Result<Option<PathBuf>, BundleError> {
    if specifier.starts_with('/') || is_relative_or_internal(specifier) {
        return resolve_local_file(importer, &resolver.local, specifier).map(Some);
    }
    if is_external_url(specifier) {
        return Ok(None);
    }
    importer.registry.resolve_bare(resolver, specifier)
}

fn import_owner<'r>(
    importer: &Importer<'r>,
    specifier: &str,
) -> Result<&'r RegisteredPackage, BundleError> {
    let importer_file = &importer.file;
    importer
        .owner
        .get_or_init(|| {
            owning_package(&importer.registry.by_name, &canonicalize_or_keep(importer_file))
        })
        .ok_or_else(|| {
            BundleError::Resolve(format!(
                "cannot resolve `{specifier}` from {} outside registered packages",
                importer_file.display()
            ))
        })
}

fn resolve_local_file(
    importer: &Importer<'_>,
    resolver: &Resolver,
    specifier: &str,
) -> Result<PathBuf, BundleError> {
    let importer_file = &importer.file;
    let owner = import_owner(importer, specifier)?;
    let resolution = resolver.resolve_file(importer_file, specifier).map_err(|err| {
        BundleError::Resolve(format!(
            "cannot resolve `{specifier}` from {}: {err}",
            importer_file.display()
        ))
    })?;
    checked_module_path(owner, &resolution.full_path())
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
    (pkg.source.manifest.exports.is_none()
        && pkg.canonical.is_absolute()
        && !name.contains('*')
        && !root.contains(['?', '#', '*']))
    .then_some(root)
}

pub(in crate::build::bundle) fn registry_resolver(registry: &PackageRegistry) -> BrowserResolver {
    let base = browser_resolver(Arc::clone(&registry.manifests));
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

fn browser_resolver(manifests: ManifestCache) -> BrowserResolver {
    let (fs, oversized) = ResolverFs::reporting(manifests);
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

fn read_package_dir(root: &Path, library: bool) -> Result<Option<RegisteredPackage>, BundleError> {
    // Discovery skips unusable manifests, but the size limit always applies.
    match load_package_dir(root, library) {
        Err(error @ BundleError::InvalidPackageName { .. }) => Err(error),
        Err(BundleError::Io { path, source })
            if source.kind() == std::io::ErrorKind::FileTooLarge =>
        {
            Err(BundleError::Io { path, source })
        }
        result => Ok(result.ok()),
    }
}

fn load_package_dir(root: &Path, library: bool) -> Result<RegisteredPackage, BundleError> {
    let path = root.join("package.json");
    let bytes = crate::files::bounded::read_text_bytes(&path)
        .map_err(|source| BundleError::Io { path: path.clone(), source })?;
    let fields = ResolutionFields::parse(&bytes)
        .map_err(|source| BundleError::PackageManifest { path, source })?;
    let name = match fields.name.as_deref().map(str::parse).transpose() {
        Ok(name) => name,
        Err(source) if library => return Err(invalid_name(root, source)),
        Err(_) => None,
    };
    Ok(RegisteredPackage::resolved(root, fields.into_manifest(name), bytes))
}

fn package_side_effect_free(
    by_name: &BTreeMap<PackageName, RegisteredPackage>,
    canonical_file: &Path,
) -> bool {
    let Some(pkg) = owning_package(by_name, canonical_file) else {
        return false;
    };
    let Ok(rel) = canonical_file.strip_prefix(&pkg.canonical) else {
        return false;
    };
    let Some(parts) = normalized_rel_parts(rel) else {
        return false;
    };
    if parts.contains(&"node_modules") {
        return false;
    }
    match &pkg.source.manifest.side_effects {
        SideEffects::All => false,
        SideEffects::None => true,
        SideEffects::Globs(globs) => {
            let path = parts.join("/");
            !globs.iter().any(|glob| matches_side_effect(glob, &path, parts.last().copied()))
        }
    }
}

fn normalized_rel_parts(rel: &Path) -> Option<Vec<&str>> {
    rel.components()
        .filter_map(|comp| match comp {
            std::path::Component::Normal(s) => Some(s.to_str()),
            std::path::Component::CurDir => None,
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => Some(None),
        })
        .collect()
}

fn matches_side_effect(glob: &str, path: &str, file_name: Option<&str>) -> bool {
    crate::glob::matches_glob(glob.strip_prefix("./").unwrap_or(glob), path)
        || (!glob.contains('/')
            && file_name.is_some_and(|name| crate::glob::matches_glob(glob, name)))
}

// Keep legacy folder mappings, arrays and encoded targets on sofi's rules.
// Oxc 11.25 also continues to the next condition after a nested null.
fn native_exports(value: &ExportNode) -> bool {
    let ExportNode::Object(map) = value else { return false };
    map.iter().all(|(key, target)| {
        (key.as_ref() == "." || key.starts_with("./"))
            && !key.ends_with('/')
            // Oxc skips suffix patterns with empty captures, possibly falling
            // through a more specific null mapping to a broader public one.
            && !key.trim_end_matches('*').contains('*')
            && (matches!(target, ExportNode::Null) || native_target(target))
    })
}

fn native_target(value: &ExportNode) -> bool {
    match value {
        ExportNode::String(path) => {
            sofi_types::exports::is_package_target(path) && !path.contains(['%', '?', '#', '\\'])
        }
        ExportNode::Object(map) => map.iter().all(|(_, target)| native_target(target)),
        ExportNode::Null | ExportNode::Array(_) | ExportNode::Other => false,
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
    checked_module_path(pkg, &resolution.full_path())
}

fn checked_module_path(pkg: &RegisteredPackage, path: &Path) -> Result<PathBuf, BundleError> {
    // Visit the path we checked. Only an initial failure needs the old visit-time retry.
    let file = if let Ok(canonical) = crate::files::bounded::canonicalize(path) {
        canonical
    } else {
        check_containment(pkg, path)?;
        canonicalize_or_keep(path)
    };
    check_containment(pkg, &file)?;
    Ok(file)
}

fn check_containment(pkg: &RegisteredPackage, file: &Path) -> Result<(), BundleError> {
    if !file.starts_with(&pkg.canonical) {
        return Err(BundleError::Resolve(format!(
            "resolved path {} escapes package directory {}",
            file.display(),
            pkg.root.display()
        )));
    }
    Ok(())
}

fn is_external_url(specifier: &str) -> bool {
    specifier.starts_with("http://")
        || specifier.starts_with("https://")
        || specifier.starts_with("data:")
}

/// Returns the canonical path if present, or the supplied path otherwise.
#[must_use]
pub(crate) fn canonicalize_or_keep(path: &Path) -> PathBuf {
    crate::files::bounded::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rstest::{fixture, rstest};
    use sofi_test_common::fixture;
    use tempfile::TempDir;

    use crate::build::bundle::{PackageRegistry, bundle_esm};

    #[fixture]
    fn dir() -> TempDir {
        tempfile::tempdir().unwrap()
    }

    fn write_file(base: &Path, rel: &str, content: &str) {
        let path = base.join(rel);
        drop(fixture::create_dir(path.parent().unwrap()));
        fixture::write(path, content).unwrap();
    }

    fn write_files(base: &Path, files: &[(&str, &str)]) {
        let (): () = files.iter().map(|&(rel, content)| write_file(base, rel, content)).collect();
    }

    #[rstest]
    fn relative_entry_into_a_nested_package_uses_its_own_import_boundary(dir: TempDir) {
        let outer = dir.path();
        let inner = outer.join("child");
        write_files(
            outer,
            &[
                ("package.json", r#"{"name":"shell"}"#),
                ("index.js", "import './child/start.js';"),
                ("private.js", "export {};"),
                ("child/package.json", r#"{"name":"widget"}"#),
                ("child/start.js", "import '../private.js';"),
            ],
        );
        let registry = PackageRegistry::new(&[], &[outer.to_path_buf(), inner]).unwrap();
        assert_escape(&registry, "shell/index.js", "private.js");
        drop(dir);
    }

    #[cfg(unix)]
    #[rstest]
    fn a_second_local_import_must_not_follow_a_directory_link_outside_the_root(dir: TempDir) {
        let root = dir.path().join("pkg");
        write_files(
            dir.path(),
            &[
                ("pkg/package.json", r#"{"name":"kit"}"#),
                ("pkg/index.js", "import './a.js'; import './link/out.js';"),
                ("pkg/a.js", "export {};"),
                ("out.js", "export {};"),
            ],
        );
        fixture::symlink("..", root.join("link")).unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        assert_escape(&registry, "kit/index.js", "out.js");
        drop(dir);
    }

    fn assert_escape(registry: &PackageRegistry, entry: &str, file: &str) {
        let entries = [entry.to_owned()];
        let message = bundle_esm(registry, &entries).unwrap_err().to_string();
        assert!(message.contains("escapes package directory"), "{message}");
        assert!(message.contains(file), "{message}");
    }
}
