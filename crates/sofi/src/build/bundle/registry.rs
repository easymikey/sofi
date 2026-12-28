//! Package directory metadata and browser specifier resolution for ESM bundling.

use std::{
    cell::OnceCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use oxc_resolver::{EnforceExtension, ResolveOptions, ResolverGeneric};
use serde_json::Value;
use sofi_core::exports::{BROWSER, browser_entry, export_target};
use sofi_types::package_name::{PackageId, PackageName};

use crate::{
    build::bundle::error::BundleError,
    packages::exports::{ResolverFs, is_relative_or_internal, split_bare},
};

/// Whether a package declares top-level module evaluation side effects.
#[derive(Debug, Clone, Default)]
enum SideEffectsPolicy {
    #[default]
    All,
    None,
    Globs(Vec<SideEffectGlob>),
}

#[derive(Debug, Clone)]
struct SideEffectGlob {
    pattern: String,
    match_basename: bool,
}

/// Parsed `exports` field of a package manifest.
#[derive(Debug, Clone)]
enum PackageExports {
    None,
    Native(Value),
    Custom(Value),
}

impl PackageExports {
    fn from_value(value: Option<Value>) -> Self {
        match value {
            None => Self::None,
            Some(val) if native_exports(&val) => Self::Native(val),
            Some(val) => Self::Custom(val),
        }
    }
}

/// A resolved ESM package directory (canonicalized when available on disk).
#[derive(Debug, Clone)]
pub(in crate::build) struct RegisteredPackage {
    pub(crate) root: PathBuf,
    pub(crate) canonical: PathBuf,
    name: Option<String>,
    entry: String,
    exports: PackageExports,
    side_effects: SideEffectsPolicy,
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
            exports: PackageExports::from_value(manifest.exports.clone()),
            side_effects: read_side_effects(root),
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

    pub(in crate::build::bundle) fn importer<'r, 'p>(&'r self, file: &'p Path) -> Importer<'r, 'p> {
        Importer { registry: self, file, owner: OnceCell::new() }
    }

    #[cfg(test)]
    pub(in crate::build::bundle) fn resolve_from_file(
        &self,
        resolver: &BrowserResolver,
        importer_file: &Path,
        specifier: &str,
    ) -> Result<Option<PathBuf>, BundleError> {
        resolve_import(&self.importer(importer_file), resolver, specifier)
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
    if matches!(pkg.exports, PackageExports::Native(_))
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
        PackageExports::Native(exports) | PackageExports::Custom(exports) => {
            export_target(exports, &dotted, BROWSER)
        }
        PackageExports::None => Some(dotted),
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
pub(in crate::build::bundle) struct Importer<'r, 'p> {
    registry: &'r PackageRegistry,
    file: &'p Path,
    owner: OnceCell<Option<&'r RegisteredPackage>>,
}

pub(in crate::build::bundle) fn resolve_import(
    importer: &Importer<'_, '_>,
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
    importer: &Importer<'r, '_>,
    specifier: &str,
) -> Result<&'r RegisteredPackage, BundleError> {
    let importer_file = importer.file;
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

// A copied module still requests its original URL. Never substitute the link's
// canonical target for that URL, even when both are inside the same package.
pub(in crate::build::bundle) fn check_copy_import(
    importer: &Importer<'_, '_>,
    specifier: &str,
    target: &Path,
) -> Result<(), BundleError> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return Ok(());
    }
    let requested = importer.file.with_file_name(specifier);
    if requested == target {
        return Ok(());
    }
    let path = sofi_types::paths::normal(&requested);
    if path == target {
        return Ok(());
    }
    let root = &import_owner(importer, specifier)?.canonical;
    let link = crate::link_under(root, &path).map_err(|source| BundleError::Io { path, source })?;
    if let Some(link) = link {
        return Err(BundleError::Resolve(format!(
            "cannot vendor `{specifier}` from {} through symbolic link {} without bundling",
            importer.file.display(),
            link.display()
        )));
    }
    Ok(())
}

fn resolve_local_file(
    importer: &Importer<'_, '_>,
    resolver: &Resolver,
    specifier: &str,
) -> Result<PathBuf, BundleError> {
    let importer_file = importer.file;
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
    (matches!(pkg.exports, PackageExports::None)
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
    let read = crate::files::bounded::read_text_bytes(&path)
        .map_err(|source| BundleError::Io { path: path.clone(), source })?;
    let mut json: Value = serde_json::from_slice(&read)
        .map_err(|source| BundleError::PackageManifest { path, source })?;
    Ok(RegisteredPackage {
        root: root.into(),
        canonical: canonicalize_or_keep(root),
        name: json.get("name").and_then(Value::as_str).map(str::to_owned),
        entry: browser_entry(&json),
        exports: PackageExports::from_value(json.get_mut("exports").map(Value::take)),
        side_effects: parse_side_effects(json.get("sideEffects")),
    })
}

fn read_side_effects(root: &Path) -> SideEffectsPolicy {
    let path = root.join("package.json");
    let Ok(bytes) = crate::files::bounded::read_text_bytes(&path) else {
        return SideEffectsPolicy::All;
    };
    let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
        return SideEffectsPolicy::All;
    };
    parse_side_effects(json.get("sideEffects"))
}

fn parse_side_effects(value: Option<&Value>) -> SideEffectsPolicy {
    let Some(value) = value else { return SideEffectsPolicy::All };
    match value {
        Value::Bool(false) => SideEffectsPolicy::None,
        Value::Array(items) => parse_side_effect_globs(items),
        Value::Bool(true)
        | Value::Null
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_) => SideEffectsPolicy::All,
    }
}

fn parse_side_effect_globs(items: &[Value]) -> SideEffectsPolicy {
    if items.is_empty() {
        return SideEffectsPolicy::None;
    }
    let Some(globs) = items.iter().map(parse_one_side_effect_glob).collect::<Option<Vec<_>>>()
    else {
        return SideEffectsPolicy::All;
    };
    SideEffectsPolicy::Globs(globs)
}

fn parse_one_side_effect_glob(value: &Value) -> Option<SideEffectGlob> {
    let raw = value.as_str()?;
    let match_basename = !raw.contains('/');
    let normalized = raw.strip_prefix("./").unwrap_or(raw);
    Some(SideEffectGlob { pattern: normalized.to_owned(), match_basename })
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
    let rel_slash = parts.join("/");
    let file_name = parts.last().copied();
    matches_side_effects(&pkg.side_effects, &rel_slash, file_name)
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

fn matches_side_effects(
    policy: &SideEffectsPolicy,
    rel_slash: &str,
    file_name: Option<&str>,
) -> bool {
    match policy {
        SideEffectsPolicy::All => false,
        SideEffectsPolicy::None => true,
        SideEffectsPolicy::Globs(globs) => !globs.iter().any(|glob| {
            crate::glob::matches_glob(&glob.pattern, rel_slash)
                || (glob.match_basename
                    && file_name.is_some_and(|name| crate::glob::matches_glob(&glob.pattern, name)))
        }),
    }
}

// Keep legacy folder mappings, arrays and encoded targets on sofi's rules.
// Oxc 11.25 also continues to the next condition after a nested null.
fn native_exports(value: &Value) -> bool {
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

fn native_target(value: &Value) -> bool {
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

    use crate::build::bundle::{PackageRegistry, bundle_esm, reachable_package_files};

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
        let message = reachable_package_files(registry, &entries).unwrap_err().to_string();
        assert_eq!(bundle_esm(registry, &entries).unwrap_err().to_string(), message);
        assert!(message.contains("escapes package directory"), "{message}");
        assert!(message.contains(file), "{message}");
    }
}
