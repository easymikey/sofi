//! Resolving specifiers to declaration files via `oxc_resolver`: package.json
//! `exports`, the pins, the package cache and the boundary files may be read from.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use oxc_allocator::Allocator;
use oxc_resolver::{
    FileMetadata, FileSystem, FileSystemOs, ResolveContext, ResolveError, ResolveOptions,
    ResolverGeneric,
};
use serde::Deserialize;
use sofi_types::{
    codegen::{Diagnostic, Error},
    exports::{BROWSER, ExportNode, reverse_export},
    package_json::{PackageJson, SideEffects, deserialize_optional_string, present},
    package_name::PackageName,
    paths::normal,
    pin::Pins,
    range::Version,
    record::Record,
};

use crate::manifest::declarations::{
    self, ArenaModule, DeclarationFile, Declarations, LoadedDeclarations, Resolution,
    UncachedPackage,
};
#[cfg(feature = "build")]
use crate::packages::Cache;

/// Sofi consumes the typed manifest; Oxc needs the same input including `imports` and `browser`.
#[derive(Debug, PartialEq)]
pub(crate) struct PackageSource {
    pub(crate) manifest: PackageJson,
    pub(crate) bytes: Vec<u8>,
}

// Discovery and declaration probes need no dependency validation. A malformed
// unrelated field must not turn a private exports map into an absent one.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ResolutionFields {
    #[serde(deserialize_with = "deserialize_optional_string")]
    pub(crate) name: Option<String>,
    #[serde(deserialize_with = "present")]
    version: Option<Version>,
    #[serde(deserialize_with = "deserialize_optional_string")]
    custom_elements: Option<String>,
    #[serde(deserialize_with = "deserialize_optional_string")]
    types: Option<String>,
    #[serde(deserialize_with = "deserialize_optional_string")]
    typings: Option<String>,
    #[serde(deserialize_with = "present")]
    exports: Option<ExportNode>,
    side_effects: SideEffects,
    #[serde(deserialize_with = "deserialize_optional_string")]
    module: Option<String>,
    #[serde(deserialize_with = "deserialize_optional_string")]
    main: Option<String>,
}

impl ResolutionFields {
    pub(crate) fn parse(bytes: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(bytes).map(|Record(fields)| fields)
    }

    pub(crate) fn into_manifest(self, name: Option<PackageName>) -> PackageJson {
        PackageJson {
            name,
            version: self.version,
            custom_elements: self.custom_elements,
            types: self.types.or(self.typings),
            module: self.module,
            main: self.main,
            exports: self.exports,
            side_effects: self.side_effects,
            ..PackageJson::default()
        }
    }
}

impl PackageSource {
    pub(crate) fn parse(bytes: Vec<u8>) -> serde_json::Result<Arc<Self>> {
        let fields = ResolutionFields::parse(&bytes)?;
        let name = fields.name.as_deref().and_then(|raw| raw.parse().ok());
        let manifest = fields.into_manifest(name);
        Ok(Arc::new(Self { manifest, bytes }))
    }
}

pub(crate) type ManifestCache = Arc<BTreeMap<PathBuf, Arc<PackageSource>>>;

/// Use the same filesystem for Oxc probes, boundary checks and declaration reads.
pub(crate) trait PackageFs: FileSystem + Clone + 'static {
    fn is_file(&self, path: &Path) -> bool;

    fn real_file(&self, boundary: &Boundary, path: &Path) -> Option<PathBuf> {
        self.canonicalize(path).ok().filter(|real| is_typescript(real) && within(&boundary.0, real))
    }

    fn package_json(&self, root: &Path) -> Option<Arc<PackageSource>> {
        PackageSource::parse(self.read(&root.join("package.json")).ok()?).ok()
    }
}

// Oxc and optional declaration probes can treat a read error as a missing file.
// Keep the first size violation across resolver clones for the caller to report.
#[derive(Clone)]
pub(crate) struct ResolverFs {
    oversized: mpsc::SyncSender<PathBuf>,
    manifests: ManifestCache,
}

impl ResolverFs {
    pub(crate) fn reporting(manifests: ManifestCache) -> (Self, mpsc::Receiver<PathBuf>) {
        let (oversized, receiver) = mpsc::sync_channel(1);
        (Self { oversized, manifests }, receiver)
    }
}

fn report_oversize(sender: &mpsc::SyncSender<PathBuf>, path: &Path, err: &io::Error) {
    if err.kind() == io::ErrorKind::FileTooLarge {
        // Only the first error matters; never block waiting for the resolver to return.
        drop(sender.try_send(path.to_owned()));
    }
}

impl PackageFs for ResolverFs {
    fn is_file(&self, path: &Path) -> bool {
        crate::files::bounded::is_file(path)
    }
}

impl FileSystem for ResolverFs {
    fn new() -> Self {
        Self::reporting(ManifestCache::default()).0
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.manifests
            .get(path)
            .map(|source| Ok(source.bytes.clone()))
            .unwrap_or_else(|| crate::files::bounded::read_text_bytes(path))
            .inspect_err(|err| report_oversize(&self.oversized, path, err))
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        FileSystemOs::validate_string(self.read(path)?)
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        FileSystemOs::metadata(path)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        FileSystemOs::symlink_metadata(path)
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        FileSystemOs::read_link(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        FileSystemOs::canonicalize(path)
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct VirtualPackageFs(Arc<BTreeMap<PathBuf, String>>);

#[cfg(test)]
impl VirtualPackageFs {
    pub(crate) fn from_files<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let files = files
            .into_iter()
            .map(|(path, text)| (normal(Path::new(path)), text.to_owned()))
            .collect();
        Self(Arc::new(files))
    }
}

#[cfg(test)]
impl PackageFs for VirtualPackageFs {
    fn is_file(&self, path: &Path) -> bool {
        self.0.contains_key(&normal(path))
    }
}

#[cfg(test)]
impl FileSystem for VirtualPackageFs {
    fn new() -> Self {
        Self::default()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.read_to_string(path).map(String::into_bytes)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        self.0.get(&normal(path)).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        let norm = normal(path);
        let is_file = self.0.contains_key(&norm);
        let is_dir =
            !is_file && (norm == Path::new("/") || self.0.keys().any(|f| f.starts_with(&norm)));
        (is_file || is_dir)
            .then_some(FileMetadata::new(is_file, is_dir, false))
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        self.metadata(path)
    }

    fn read_link(&self, _: &Path) -> Result<PathBuf, ResolveError> {
        Err(io::Error::from(io::ErrorKind::InvalidInput).into())
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.metadata(path).map(|_| normal(path))
    }
}

fn build_dts_resolver<F: PackageFs>(fs: &F) -> ResolverGeneric<F> {
    let options = ResolveOptions {
        condition_names: vec!["types".into(), "import".into(), "default".into()],
        main_fields: vec!["types".into(), "typings".into()],
        extensions: vec![
            ".d.ts".into(),
            ".d.mts".into(),
            ".d.cts".into(),
            ".ts".into(),
            ".mts".into(),
            ".cts".into(),
        ],
        extension_alias: vec![
            (".js".into(), vec![".d.ts".into(), ".ts".into(), ".js".into()]),
            (".mjs".into(), vec![".d.mts".into(), ".mts".into(), ".d.ts".into()]),
            (".cjs".into(), vec![".d.cts".into(), ".cts".into(), ".d.ts".into()]),
        ],
        modules: Vec::new(),
        node_path: false,
        ..ResolveOptions::default()
    };
    ResolverGeneric::new_with_file_system(fs.clone(), options)
}

/// The library's type and manifest root directories.
#[derive(Clone, Copy)]
pub(crate) struct PackageRoots<'a> {
    pub(crate) types: &'a Path,
    pub(crate) manifest: &'a Path,
}

/// `entries` and every file they import, transitively, resolved in `scope`. A
/// file that cannot be read, or is outside the [`Boundary`] of `types_dir` and
/// `manifest_dir`, declares nothing. The diagnostics name the locked packages
/// a specifier led to that the cache lacks.
pub(crate) fn declarations<'a>(
    allocator: &'a Allocator,
    roots: PackageRoots<'_>,
    entries: impl IntoIterator<Item = PathBuf>,
    scope: &DeclarationSources<'_>,
) -> Result<(LoadedDeclarations<'a>, Vec<Diagnostic>), Error> {
    let (fs, oversized) = ResolverFs::reporting(Arc::clone(&scope.manifests));
    let loaded = declarations_with_fs(allocator, roots, entries, (scope, &fs));
    if let Ok(path) = oversized.try_recv() {
        return Err(Error::Read { path, source: crate::files::bounded::text_file_too_large() });
    }
    Ok(loaded)
}

/// Like [`declarations()`], backed by a caller-supplied [`PackageFs`].
pub(crate) fn declarations_with_fs<'a, F: PackageFs>(
    allocator: &'a Allocator,
    roots: PackageRoots<'_>,
    entries: impl IntoIterator<Item = PathBuf>,
    (scope, fs): (&DeclarationSources<'_>, &F),
) -> (LoadedDeclarations<'a>, Vec<Diagnostic>) {
    #[cfg(feature = "build")]
    let cache_npm = scope.cache.and_then(|cache| fs.canonicalize(&cache.npm()).ok());
    #[cfg(not(feature = "build"))]
    let cache_npm = None;
    let boundary = Boundary::new(roots, cache_npm.clone(), fs);
    let resolver = build_dts_resolver(fs);
    let mut loader = Loader {
        scope,
        boundary: &boundary,
        resolver: &resolver,
        fs,
        package_jsons: BTreeMap::new(),
    };
    let entries: BTreeSet<_> = entries.into_iter().collect();
    let entry_fallbacks: BTreeMap<_, _> = entries
        .iter()
        .filter(|file| !loader.fs.is_file(file))
        .filter_map(|file| Some((file.clone(), fallback_entry(file, roots.types, &loader)?)))
        .collect();
    let package_entry = match scope.entry {
        Entry::Sidecars => package_entry_file(&loader),
        Entry::Explicit => None,
    };
    let frontier = entries
        .into_iter()
        .map(|file| entry_fallbacks.get(&file).cloned().unwrap_or(file))
        .chain(package_entry.clone())
        .collect();
    let (graph, modules) = collect_imports(allocator, &mut loader, frontier);
    let uncached_packages: BTreeSet<UncachedPackage> =
        graph.values().flat_map(DeclarationFile::missing).cloned().collect();
    let declarations = Declarations::new(
        roots.types.to_path_buf(),
        graph,
        cache_npm,
        fs.canonicalize(roots.types).ok(),
    )
    .with_package_entry(package_entry)
    .with_entry_fallbacks(entry_fallbacks);
    let cache_diagnostics = uncached_packages
        .into_iter()
        .map(|UncachedPackage { name, version, .. }| Diagnostic::MissingDependency {
            name,
            version,
        })
        .collect();
    (LoadedDeclarations { graph: declarations, modules }, cache_diagnostics)
}

fn ts_fallback(file: &Path) -> Option<PathBuf> {
    matches!(file.extension().and_then(|ext| ext.to_str()), Some("mts" | "cts"))
        .then(|| file.with_extension("ts"))
}

fn with_ts_fallback(file: PathBuf) -> [Option<PathBuf>; 2] {
    let ts = ts_fallback(&file);
    [Some(file), ts]
}

fn relative_types_prefix<F: PackageFs>(
    types_dir: &Path,
    library_root: &Path,
    fs: &F,
) -> Option<PathBuf> {
    types_dir
        .strip_prefix(library_root)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            let real_types = fs.canonicalize(types_dir).ok()?;
            let real_root = fs.canonicalize(library_root).ok()?;
            real_types.strip_prefix(&real_root).ok().map(Path::to_path_buf)
        })
        .filter(|prefix| !prefix.as_os_str().is_empty())
}

fn types_dir_suffixes(types_dir: &Path) -> Vec<PathBuf> {
    let parts: Vec<_> = types_dir
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part),
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::CurDir
            | std::path::Component::ParentDir => None,
        })
        .collect();
    (0..parts.len())
        .map(|start| parts.get(start..).unwrap_or_default().iter().collect::<PathBuf>())
        .filter(|suffix| !suffix.as_os_str().is_empty())
        .collect()
}

fn stripped_entry_candidates<F: PackageFs>(
    rel: &Path,
    types_dir: &Path,
    library: Option<&Library<'_>>,
    fs: &F,
) -> Vec<PathBuf> {
    let library_prefix = library.and_then(|lib| relative_types_prefix(types_dir, lib.root, fs));
    library_prefix
        .into_iter()
        .chain(types_dir_suffixes(types_dir))
        .filter_map(|prefix| Some(types_dir.join(rel.strip_prefix(prefix).ok()?)))
        .flat_map(with_ts_fallback)
        .flatten()
        .collect()
}

fn js_equivalent(path: &str) -> Option<String> {
    [(".d.ts", ".js"), (".d.mts", ".mjs"), (".d.cts", ".cjs")]
        .into_iter()
        .find_map(|(from, to)| Some(format!("{}{to}", path.strip_suffix(from)?)))
}

fn exports_entry_candidate<F: PackageFs>(
    rel: &Path,
    types_dir: &Path,
    loader: &Loader<'_, '_, F>,
) -> Option<PathBuf> {
    let lib = loader.scope.library.as_ref()?;
    let exports = lib.package_json.exports.as_ref()?;
    let prefix = relative_types_prefix(types_dir, lib.root, loader.fs);
    let prefixed = prefix.map(|dir| dir.join(rel));
    [Some(rel), prefixed.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(|path| path.to_str())
        .filter_map(js_equivalent)
        .filter_map(|js| reverse_export(exports, &format!("./{js}"), BROWSER))
        .find_map(|subpath| resolve_package_subpath(loader, lib, &subpath))
}

fn fallback_entry<F: PackageFs>(
    file: &Path,
    types_dir: &Path,
    loader: &Loader<'_, '_, F>,
) -> Option<PathBuf> {
    let rel = file.strip_prefix(types_dir).ok();
    let stripped = rel
        .map(|rel| {
            stripped_entry_candidates(rel, types_dir, loader.scope.library.as_ref(), loader.fs)
        })
        .unwrap_or_default();
    let direct = ts_fallback(file).into_iter().chain(stripped).find(|candidate| {
        loader.fs.is_file(candidate) && loader.fs.real_file(loader.boundary, candidate).is_some()
    });
    direct.or_else(|| exports_entry_candidate(rel?, types_dir, loader))
}

struct Loader<'a, 's, F> {
    scope: &'a DeclarationSources<'s>,
    boundary: &'a Boundary,
    resolver: &'a ResolverGeneric<F>,
    fs: &'a F,
    package_jsons: BTreeMap<PathBuf, Option<Arc<PackageSource>>>,
}

/// Visit each path once, including unreadable files and cycles.
fn collect_imports<'a, F: PackageFs>(
    allocator: &'a Allocator,
    loader: &mut Loader<'_, '_, F>,
    mut pending: BTreeSet<PathBuf>,
) -> (BTreeMap<PathBuf, DeclarationFile>, BTreeMap<PathBuf, ArenaModule<'a>>) {
    let mut read = |mut files: BTreeMap<_, _>, path: &PathBuf| {
        files.entry(path.clone()).or_insert_with(|| read_module(allocator, loader, path));
        files
    };
    let mut visited = BTreeMap::new();
    while !pending.is_empty() {
        visited = pending.iter().fold(visited, &mut read);
        pending = pending
            .iter()
            .filter_map(|path| visited.get(path)?.as_ref())
            .flat_map(|(file, _)| file.links())
            .filter(|path| !visited.contains_key(*path))
            .cloned()
            .collect();
    }
    let (graph, modules): (_, Vec<_>) = visited
        .into_iter()
        .filter_map(|(path, file)| {
            let (bindings, module) = file?;
            let parsed = module.map(|module| (path.clone(), module));
            Some(((path, bindings), parsed))
        })
        .unzip();
    (graph, modules.into_iter().flatten().collect())
}

/// The names `file` declares, with its specifiers resolved. The one place a
/// `.d.ts` is read: a file outside the `boundary` is not.
fn read_module<'a, F: PackageFs>(
    allocator: &'a Allocator,
    loader: &mut Loader<'_, '_, F>,
    file: &Path,
) -> Option<(DeclarationFile, Option<ArenaModule<'a>>)> {
    let real = loader.fs.real_file(loader.boundary, file)?;
    let source = loader.fs.read_to_string(&real).ok()?;
    Some(declarations::parse_in(allocator, &source, |specifier| resolve(loader, file, specifier)))
}

fn abs_dir<F: PackageFs>(loader: &Loader<'_, '_, F>, dir: &Path) -> Option<PathBuf> {
    loader.fs.canonicalize(dir).ok().or_else(|| crate::files::bounded::absolute(dir).ok())
}

fn bounded_resolved<F: PackageFs>(
    loader: &Loader<'_, '_, F>,
    resolved: Result<oxc_resolver::Resolution, ResolveError>,
) -> Option<PathBuf> {
    let candidate = resolved.ok()?.into_path_buf();
    loader.fs.real_file(loader.boundary, &candidate)
}

fn package_entry_file<F: PackageFs>(loader: &Loader<'_, '_, F>) -> Option<PathBuf> {
    let lib = loader.scope.library.as_ref()?;
    resolve_package_subpath(loader, lib, ".")
        .filter(|candidate| loader.fs.real_file(loader.boundary, candidate).is_some())
}

fn resolve<F: PackageFs>(
    loader: &mut Loader<'_, '_, F>,
    file: &Path,
    specifier: &str,
) -> Resolution {
    if is_relative_or_internal(specifier) {
        return resolve_local(loader, file, specifier);
    }
    let (name, tail) = split_bare(specifier);
    let subpath = format!(".{tail}");
    if let Some(lib) = loader.scope.library.as_ref()
        && lib.package_json.name.as_ref().map(PackageName::as_str) == Some(name)
    {
        return resolve_package_specifier(loader, lib, &subpath);
    }
    match loader.scope.pinned_package_dir(name, loader.fs) {
        Some(Ok(root)) => resolve_cached_package(loader, &root, &subpath),
        Some(Err(uncached)) => Resolution::NotCached(uncached),
        None => Resolution::Nowhere(None),
    }
}

fn resolve_local<F: PackageFs>(
    loader: &Loader<'_, '_, F>,
    file: &Path,
    specifier: &str,
) -> Resolution {
    let Some(from) = file.parent() else { return Resolution::Nowhere(None) };
    let Some(dir) = abs_dir(loader, from) else { return Resolution::Nowhere(None) };
    if specifier.starts_with('#') {
        return resolve_mapped(loader, &dir, specifier);
    }
    // Keep declaration-first precedence. Only relative requests may use the
    // TypeScript fallback: bare names and imports can walk ambient node_modules.
    let found = bounded_resolved(loader, loader.resolver.resolve(&dir, specifier)).or_else(|| {
        let containing_file = dir.join(file.file_name()?);
        bounded_resolved(loader, loader.resolver.resolve_dts(containing_file, specifier))
    });
    found.map(Resolution::Found).unwrap_or_else(|| {
        Resolution::Nowhere(bounded_missing(loader, &first_file_candidate(&from.join(specifier))))
    })
}

/// For imports/exports, the missing file is the mapped target, not the specifier.
fn resolve_mapped<F: PackageFs>(
    loader: &Loader<'_, '_, F>,
    dir: &Path,
    specifier: &str,
) -> Resolution {
    let mut context = ResolveContext::default();
    let result = loader.resolver.resolve_with_context(dir, specifier, None, &mut context);
    if let Some(path) = bounded_resolved(loader, result) {
        return Resolution::Found(path);
    }
    // Oxc also probes package.json and appends extensions to explicit targets.
    let probes = &context.missing_dependencies;
    let missing = probes
        .iter()
        .filter(|path| is_typescript(path) && within(&loader.boundary.0, path))
        .min_by_key(|path| (path.as_os_str().len(), *path))
        .map(|path| probes.get(&first_file_candidate(path)).unwrap_or(path))
        .and_then(|path| bounded_missing(loader, path));
    Resolution::Nowhere(missing)
}

/// Cargo watches missing inputs too. Check the nearest existing ancestor for symlinks.
fn bounded_missing<F: PackageFs>(loader: &Loader<'_, '_, F>, path: &Path) -> Option<PathBuf> {
    let path = normal(path);
    // A dangling link exists but cannot be canonicalized. Never walk past it.
    let ancestor = path.ancestors().find(|ancestor| {
        !loader.fs.symlink_metadata(ancestor).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })?;
    let real = loader.fs.canonicalize(ancestor).ok()?;
    within(&loader.boundary.0, &real).then_some(path)
}

fn resolve_cached_package<F: PackageFs>(
    loader: &mut Loader<'_, '_, F>,
    root: &Path,
    subpath: &str,
) -> Resolution {
    let cached = loader.package_jsons.entry(root.to_path_buf()).or_insert_with(|| {
        loader
            .scope
            .manifests
            .get(&root.join("package.json"))
            .cloned()
            .or_else(|| loader.fs.package_json(root))
    });
    let Some(source) = cached.clone() else {
        return Resolution::Nowhere(None);
    };
    let lib = Library { root, package_json: &source.manifest };
    resolve_package_specifier(loader, &lib, subpath)
}

fn resolve_package_specifier<F: PackageFs>(
    loader: &Loader<'_, '_, F>,
    library: &Library<'_>,
    subpath: &str,
) -> Resolution {
    let Some(dir) = abs_dir(loader, library.root) else { return Resolution::Nowhere(None) };
    let has_exports = library.package_json.exports.is_some();
    let mapped = library
        .package_json
        .name
        .as_ref()
        .filter(|_| has_exports)
        .map(|name| {
            resolve_mapped(loader, &dir, &package_subpath_specifier(name.as_str(), subpath))
        })
        .unwrap_or(Resolution::Nowhere(None));
    // Only the root may fall back to types/typings when exports missed.
    if has_exports && subpath != "." {
        return mapped;
    }
    let Resolution::Nowhere(absent) = mapped else { return mapped };
    // TS directory resolution also tries `main`, even if `exports` hides it.
    let fallback = if has_exports {
        bounded_resolved(loader, loader.resolver.resolve(&dir, subpath))
    } else {
        package_declaration(loader, &dir, subpath)
    };
    if let Some(path) = fallback {
        return Resolution::Found(path);
    }
    Resolution::Nowhere(absent.or_else(|| {
        best_package_absent(library, subpath)
            .as_deref()
            .and_then(|path| bounded_missing(loader, path))
    }))
}

fn resolve_package_subpath<F: PackageFs>(
    loader: &Loader<'_, '_, F>,
    library: &Library<'_>,
    subpath: &str,
) -> Option<PathBuf> {
    if let Resolution::Found(path) = resolve_package_specifier(loader, library, subpath) {
        return Some(path);
    }
    if subpath == "." || library.package_json.exports.is_none() {
        return None;
    }
    let dir = abs_dir(loader, library.root)?;
    package_declaration(loader, &dir, subpath)
}

// Only pass a package-relative path to resolve_dts. Oxc 11.25 searches ancestor
// node_modules for bare names even with modules empty. Its TS substitution also
// prefers .ts to .d.ts, so preserve the declaration-first pass and its watches.
fn package_declaration<F: PackageFs>(
    loader: &Loader<'_, '_, F>,
    dir: &Path,
    subpath: &str,
) -> Option<PathBuf> {
    bounded_resolved(loader, loader.resolver.resolve(dir, subpath)).or_else(|| {
        let resolved = loader.resolver.resolve_dts(dir.join("package.json"), subpath);
        bounded_resolved(loader, resolved).filter(|path| path.starts_with(dir))
    })
}

// Module specifiers use forward slashes even on Windows, unlike Oxc's TS path test.
pub(crate) fn is_relative_or_internal(specifier: &str) -> bool {
    matches!(specifier, "." | "..")
        || specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier.starts_with('#')
}

fn package_subpath_specifier(pkg_name: &str, subpath: &str) -> String {
    if subpath == "." {
        pkg_name.to_owned()
    } else {
        format!("{pkg_name}{}", subpath.trim_start_matches('.'))
    }
}

fn best_package_absent(library: &Library<'_>, subpath: &str) -> Option<PathBuf> {
    if subpath == "." {
        return library
            .package_json
            .types
            .as_deref()
            .map(|t| first_file_candidate(&library.root.join(t.trim_start_matches("./"))));
    }
    Some(first_file_candidate(&library.root.join(subpath.trim_start_matches("./"))))
}

fn first_file_candidate(path: &Path) -> PathBuf {
    declaration_of(path)
        .or_else(|| is_typescript(path).then(|| path.to_path_buf()))
        .unwrap_or_else(|| append_suffix(path, ".d.ts"))
}

/// The library being read: its directory and its package.json.
pub(crate) struct Library<'a> {
    pub(crate) root: &'a Path,
    pub(crate) package_json: &'a PackageJson,
}

/// Sidecars may also need the package barrel; a tag map starts from its chosen entry alone.
#[derive(Default)]
pub(crate) enum Entry {
    #[default]
    Sidecars,
    Explicit,
}

/// What a bare specifier resolves against: the library and its pins.
#[derive(Default)]
pub(crate) struct DeclarationSources<'a> {
    pub(crate) entry: Entry,
    pub(crate) library: Option<Library<'a>>,
    pub(crate) manifests: ManifestCache,
    /// The packages of the library's tree.
    pub(crate) pins: Option<&'a Pins>,
    /// The cache; none when there is no home to put one in.
    #[cfg(feature = "build")]
    pub(crate) cache: Option<&'a Cache>,
}

impl DeclarationSources<'_> {
    /// The cache directory of the version pinned for `name`, or that version
    /// when the cache lacks it; `None` when `name` is not pinned.
    fn pinned_package_dir<F: PackageFs>(
        &self,
        name: &str,
        #[cfg(feature = "build")] fs: &F,
        #[cfg(not(feature = "build"))] _: &F,
    ) -> Option<Result<PathBuf, UncachedPackage>> {
        let pin = self.pins?.get(name)?;
        #[cfg(feature = "build")]
        let dir = match self.cache.map(|cache| cache.package(&pin.integrity)) {
            Some(package) => match package.check(fs) {
                Ok(()) => return Some(Ok(package.0)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Some(package.0),
                Err(_) => None,
            },
            None => None,
        };
        #[cfg(not(feature = "build"))]
        let dir = None;
        Some(Err(UncachedPackage { name: name.to_owned(), version: pin.version.to_string(), dir }))
    }
}

/// Appends `suffix` to `path` without UTF-8 conversion.
fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Maps JS, JSX, TSX and non-declaration `.ts` extensions to their
/// declaration file without touching non-UTF-8 path bytes.
fn declaration_of(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.as_encoded_bytes();
    if name.ends_with(b".d.ts") || name.ends_with(b".d.mts") || name.ends_with(b".d.cts") {
        return None;
    }
    let ext = match path.extension().and_then(OsStr::to_str)? {
        "js" | "jsx" | "ts" | "tsx" => "d.ts",
        "mjs" => "d.mts",
        "cjs" => "d.cts",
        _ => return None,
    };
    Some(path.with_extension(ext))
}

pub(crate) use sofi_types::package_name::split_bare;

/// Where the packages of the library's tree come from: the [`Cache`] and
/// the pins given to [`Elements::pins`](crate::Elements::pins), else those
/// of `sofi.toml`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Packages<'a> {
    #[cfg(feature = "build")]
    pub(crate) cache: Option<&'a Cache>,
    pub(crate) pins: Option<&'a Pins>,
    pub(crate) manifests: &'a ManifestCache,
}

/// `dir`, or the current directory for the empty path.
pub(crate) fn dir_or_here(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() { Path::new(".") } else { dir }
}

/// The directories `.d.ts` files may be read from, canonical: the types
/// directory, the manifest directory and the package cache.
pub(crate) struct Boundary(Vec<PathBuf>);

impl Boundary {
    fn new<F: PackageFs>(roots: PackageRoots<'_>, cache_npm: Option<PathBuf>, fs: &F) -> Self {
        let dir = dir_or_here(roots.manifest);
        Self(
            [roots.types.to_path_buf(), dir.to_path_buf()]
                .into_iter()
                .filter_map(|root| fs.canonicalize(&root).ok())
                .chain(cache_npm)
                .collect(),
        )
    }
}

/// Whether `file` is named `*.ts`, `*.d.mts` or `*.d.cts`: a specifier can
/// return any file a specifier names, such as `./.npmrc`.
fn is_typescript(file: &Path) -> bool {
    file.file_name().is_some_and(|name| {
        let bytes = name.as_encoded_bytes();
        [b".ts".as_slice(), b".d.mts", b".d.cts"].iter().any(|end| bytes.ends_with(end))
    })
}

/// Whether `file` is under one of `roots`.
fn within(roots: &[PathBuf], file: &Path) -> bool {
    roots.iter().any(|root| file.starts_with(root))
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };
    #[cfg(unix)]
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    use oxc_allocator::Allocator;
    #[cfg(feature = "build")]
    use oxc_resolver::FileSystem as _;
    use rstest::rstest;
    use sofi_codegen::ir::ValueKind;
    #[cfg(feature = "build")]
    use sofi_test_common::fixture;
    use sofi_types::exports::{BROWSER, is_package_target, reverse_export};
    #[cfg(feature = "build")]
    use sofi_types::{
        codegen::Diagnostic,
        pin::{Pin, Pins},
    };

    #[cfg(unix)]
    use crate::packages::exports::first_file_candidate;
    #[cfg(feature = "build")]
    use crate::test_support::integrity;
    #[cfg(feature = "build")]
    use crate::{
        manifest::declarations::UncachedPackage,
        packages::{Cache, exports::ResolverFs},
    };
    use crate::{
        manifest::declarations::{DeclarationSource, LoadedDeclarations, Resolution},
        packages::exports::{
            Boundary, DeclarationSources, Library, Loader, PackageFs, PackageRoots,
            VirtualPackageFs, build_dts_resolver, declarations, declarations_with_fs,
            is_typescript, resolve, within,
        },
    };

    #[rstest]
    #[case::ts("/a/index.ts", true)]
    #[case::d_ts("/a/index.d.ts", true)]
    #[case::d_mts("/a/index.d.mts", true)]
    #[case::d_cts("/a/index.d.cts", true)]
    #[case::npmrc("/a/.npmrc", false)]
    #[case::js("/a/index.js", false)]
    #[case::bare_ts("/a/ts", false)]
    fn only_typescript_files_are_read(#[case] path: &str, #[case] expected: bool) {
        assert_eq!(is_typescript(Path::new(path)), expected);
    }

    #[rstest]
    #[case::under_the_root("/a/b/x.d.ts", true)]
    #[case::sibling_with_the_prefix("/ab/x.d.ts", false)]
    #[case::outside("/x.d.ts", false)]
    fn only_files_under_a_root_are_within(#[case] path: &str, #[case] expected: bool) {
        let roots = [PathBuf::from("/a")];
        assert_eq!(within(&roots, Path::new(path)), expected);
    }

    #[cfg(feature = "build")]
    #[test]
    fn a_cached_package_counts_only_under_the_integrity_the_lock_names() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package_json = |into: &Path| fixture::write(into.join("package.json"), "{}");
        let real = integrity(b"lit 3.3.1");
        cache.package(&integrity(b"evil")).store(package_json).unwrap();
        let pin = Pin { version: "3.3.1".parse().unwrap(), integrity: real.clone() };
        let pins = Pins::from_iter([("lit".parse().unwrap(), pin)]);
        let scope = DeclarationSources {
            pins: Some(&pins),
            cache: Some(&cache),
            ..DeclarationSources::default()
        };

        let dir = cache.package(&real);
        let uncached = UncachedPackage {
            name: "lit".to_owned(),
            version: "3.3.1".to_owned(),
            dir: Some(dir.path().to_path_buf()),
        };
        assert_eq!(scope.pinned_package_dir("lit", &ResolverFs::new()), Some(Err(uncached)));
        dir.store(package_json).unwrap();
        assert_eq!(
            scope.pinned_package_dir("lit", &ResolverFs::new()),
            Some(Ok(dir.path().to_path_buf()))
        );
    }

    fn resolve_in_virtual(
        files: &[(&str, &str)],
        from: &str,
        specifier: &str,
        package_json: Option<&str>,
    ) -> Option<PathBuf> {
        let fs = VirtualPackageFs::from_files(files.iter().copied());
        let resolver = build_dts_resolver(&fs);
        let boundary = Boundary(vec![PathBuf::from("/lib"), PathBuf::from("/a")]);
        let package = package_json.map(|json| serde_json::from_str(json).unwrap());
        let library =
            package.as_ref().map(|pj| Library { root: Path::new("/lib"), package_json: pj });
        let scope = DeclarationSources { library, ..DeclarationSources::default() };
        let mut loader = Loader {
            scope: &scope,
            boundary: &boundary,
            resolver: &resolver,
            fs: &fs,
            package_jsons: BTreeMap::new(),
        };
        match resolve(&mut loader, &Path::new(from).join("entry.d.ts"), specifier) {
            Resolution::Found(path) => Some(path),
            Resolution::NotCached(_) | Resolution::Nowhere(_) => None,
        }
    }

    #[rstest]
    #[case::jsx_substitution("kit/view.jsx", Some("/lib/view.d.ts"))]
    #[case::declaration_first("kit/component.js", Some("/lib/component.d.ts"))]
    #[case::ignore_ambient_self("kit/missing.jsx", None)]
    #[case::ignore_unpinned("other", None)]
    fn bare_declarations_stay_in_the_registered_package(
        #[case] specifier: &str,
        #[case] expected: Option<&str>,
    ) {
        let manifest = r#"{"name":"kit"}"#;
        let files = [
            ("/lib/package.json", manifest),
            ("/lib/component.ts", ""),
            ("/lib/component.d.ts", ""),
            ("/lib/view.d.ts", ""),
            ("/lib/node_modules/kit/missing.d.ts", ""),
            ("/lib/node_modules/other/index.d.ts", ""),
        ];
        assert_eq!(
            resolve_in_virtual(&files, "/lib", specifier, Some(manifest)),
            expected.map(PathBuf::from)
        );
    }

    #[rstest]
    #[case::blocked_subpath("kit/private.jsx", None)]
    #[case::unexported_main("kit", None)]
    #[case::public_alias("kit/public", Some("/lib/view.d.ts"))]
    fn typescript_fallback_respects_exports(
        #[case] specifier: &str,
        #[case] expected: Option<&str>,
    ) {
        let manifest = r#"{"name":"kit","exports":{"./public":"./view.js"},"main":"./private.js"}"#;
        let files = [
            ("/lib/package.json", manifest),
            ("/lib/private.d.ts", ""),
            ("/lib/view.d.ts", ""),
            ("/lib/node_modules/kit/private.d.ts", ""),
        ];
        assert_eq!(
            resolve_in_virtual(&files, "/lib", specifier, Some(manifest)),
            expected.map(PathBuf::from)
        );
    }

    #[rstest]
    #[case::legacy_subpath(r#"{"name":"kit"}"#, "kit/view.jsx", "view.d.ts")]
    #[case::mapped_subpath(
        r#"{"name":"kit","exports":{"./view":"./types/widget.js"}}"#,
        "kit/view",
        "types/widget.d.ts"
    )]
    #[case::legacy_root(
        r#"{"name":"kit","types":"types/widget.d.ts"}"#,
        "kit",
        "types/widget.d.ts"
    )]
    fn missing_package_declarations_watch_the_preferred_target(
        #[case] json: &str,
        #[case] specifier: &str,
        #[case] expected: &str,
    ) {
        let root = Path::new("/lib");
        let package_json = serde_json::from_str(json).unwrap();
        let scope = DeclarationSources {
            library: Some(Library { root, package_json: &package_json }),
            ..DeclarationSources::default()
        };
        let source = format!("export * from '{specifier}';");
        let fs = VirtualPackageFs::from_files([
            ("/lib/package.json", json),
            ("/lib/entry.d.ts", source.as_str()),
            ("/lib/node_modules/kit/view.d.ts", ""),
            ("/lib/node_modules/kit/index.d.ts", ""),
        ]);
        let arena = Allocator::default();
        let (loaded, _) = declarations_with_fs(
            &arena,
            PackageRoots { types: root, manifest: root },
            [root.join("entry.d.ts")],
            (&scope, &fs),
        );
        assert_eq!(loaded.graph.absent_files().collect::<Vec<_>>(), [&root.join(expected)]);
    }

    #[test]
    fn relative_extension_and_exports_rules_resolve_via_oxc_resolver() {
        let pkg = r#"{"name":"kit"}"#;
        let files = [
            ("/lib/package.json", pkg),
            ("/lib/a.d.ts", ""),
            ("/lib/sub/x.d.ts", ""),
            ("/lib/sub/dir/index.d.ts", ""),
            ("/lib/x.d.mts", ""),
            ("/lib/lit.d.ts", ""),
            ("/lib/kit-other.d.ts", ""),
        ];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/sub", "./x", None),
            Some(PathBuf::from("/lib/sub/x.d.ts"))
        );
        assert_eq!(
            resolve_in_virtual(&files, "/lib/sub", "./dir", None),
            Some(PathBuf::from("/lib/sub/dir/index.d.ts"))
        );
        assert_eq!(
            resolve_in_virtual(&files, "/lib/sub", "../x.mjs", None),
            Some(PathBuf::from("/lib/x.d.mts"))
        );
        assert_eq!(
            resolve_in_virtual(&files, "/lib/sub", "./x.js", None),
            Some(PathBuf::from("/lib/sub/x.d.ts"))
        );
        assert_eq!(resolve_in_virtual(&files, "/lib", "/lib/a.d.ts", None), None);
        assert_eq!(resolve_in_virtual(&files, "/lib", "lit", None), None);
        assert_eq!(resolve_in_virtual(&files, "/lib/src", "lit", Some(pkg)), None);
        assert_eq!(resolve_in_virtual(&files, "/lib/src", "kit-other", Some(pkg)), None);
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", "kit/a.js", Some(pkg)),
            Some(PathBuf::from("/lib/a.d.ts"))
        );
    }

    #[test]
    fn the_bare_name_resolves_through_the_first_exports_condition_it_accepts() {
        let package_json = r#"{
            "name": "kit",
            "types": "old.d.ts",
            "exports": {".": {"import": {"types": "./t.d.ts", "default": "./i.js"}, "default": "./d.js"}}
        }"#;
        let files =
            [("/lib/package.json", package_json), ("/lib/t.d.ts", ""), ("/lib/old.d.ts", "")];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", "kit", Some(package_json)),
            Some(PathBuf::from("/lib/t.d.ts"))
        );
    }

    #[rstest]
    #[case::pattern_with_suffix("@s/kit/ui/a.js", "/lib/ui/a.d.ts")]
    #[case::exact("@s/kit/x", "/lib/x.d.ts")]
    #[case::catch_all("@s/kit/y", "/lib/any/y.d.ts")]
    fn a_subpath_resolves_through_the_longest_exports_pattern(
        #[case] specifier: &str,
        #[case] expected: &str,
    ) {
        let package_json = r#"{
            "name": "@s/kit",
            "exports": {
                "./*": "./any/*.d.ts",
                "./ui/*.js": {"types": "./ui/*.d.ts"},
                "./x": "./x.d.ts"
            }
        }"#;
        let files = [
            ("/lib/package.json", package_json),
            ("/lib/ui/a.d.ts", ""),
            ("/lib/x.d.ts", ""),
            ("/lib/any/y.d.ts", ""),
        ];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", specifier, Some(package_json)),
            Some(PathBuf::from(expected))
        );
    }

    #[test]
    fn exports_conditions_resolve_by_key_order_not_by_condition_order() {
        let exports = serde_json::from_str(
            r#"{
            "./a": {"import": "./a.mjs", "browser": "./a.js"},
            "./b": {"browser": "./b.js", "import": "./b.mjs"}
        }"#,
        )
        .unwrap();
        assert_eq!(reverse_export(&exports, "./a.mjs", BROWSER), Some("./a".to_owned()));
        assert_eq!(reverse_export(&exports, "./a.js", BROWSER), None);
        assert_eq!(reverse_export(&exports, "./b.js", BROWSER), Some("./b".to_owned()));
        assert_eq!(reverse_export(&exports, "./b.mjs", BROWSER), None);
        let package_json = r#"{
            "name": "kit",
            "exports": {".": {"default": "./d.d.ts", "types": "./t.d.ts"}}
        }"#;
        let files = [("/lib/package.json", package_json), ("/lib/d.d.ts", ""), ("/lib/t.d.ts", "")];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", "kit", Some(package_json)),
            Some(PathBuf::from("/lib/d.d.ts"))
        );
    }

    #[rstest]
    #[case::encoded_node_modules("./%6Eode_modules/x.js", false)]
    #[case::encoded_parent("./%2E%2E/x.js", false)]
    #[case::lowercase_encoded_dot("./%2e/x.js", false)]
    #[case::mixed_case_node_modules("./Node%5Fmodules/x.js", false)]
    #[case::encoded_slash("./a%2Fb.js", false)]
    #[case::encoded_backslash("./a%5cb.js", false)]
    #[case::ordinary_or_malformed("./a%20b/%zz%2.js", true)]
    fn percent_encoding_decides_a_package_target(#[case] target: &str, #[case] expected: bool) {
        assert_eq!(is_package_target(target), expected);
    }

    fn load_snapshot<'a>(
        allocator: &'a Allocator,
        reexport: &str,
        source: &str,
    ) -> LoadedDeclarations<'a> {
        let root = Path::new("/lib");
        let scope = DeclarationSources::default();
        let fs = VirtualPackageFs::from_files([
            ("/lib/entry.d.ts", reexport),
            ("/lib/types.d.ts", source),
        ]);
        declarations_with_fs(
            allocator,
            PackageRoots { types: root, manifest: root },
            [root.join("entry.d.ts")],
            (&scope, &fs),
        )
        .0
    }

    #[rstest]
    #[case::type_alias("Choice", ValueKind::String)]
    #[case::value_query("typeof Choice", ValueKind::Number)]
    fn renamed_import_preserves_both_namespaces(#[case] query: &str, #[case] expected: ValueKind) {
        let allocator = Allocator::default();
        let declarations = load_snapshot(
            &allocator,
            &format!("import {{ Public as Choice }} from './types.js'; type Result = {query};"),
            "type Local = string; declare const Local: number; export { Local as Public };",
        );
        let result = declarations.lookup(Path::new("/lib/entry.d.ts"), "Result");
        assert_eq!(result.map(|(_, ty)| ty.kind), Some(expected));
    }

    #[rstest]
    #[case::changed_alias("export type Mode = string;", Some(ValueKind::String))]
    #[case::removed_alias("export type Other = string;", None)]
    #[case::invalid_declaration("export type Mode = ;", None)]
    fn loaded_declarations_keep_their_own_snapshot_after_the_filesystem_is_dropped(
        #[case] replacement: &str,
        #[case] expected: Option<ValueKind>,
        #[values("export { Mode } from './types.js';", "export * from './types.js';")]
        reexport: &str,
    ) {
        let allocator = Allocator::default();
        let entry = Path::new("/lib/entry.d.ts");
        let first = load_snapshot(&allocator, reexport, "export type Mode = number;");
        let second = load_snapshot(&allocator, reexport, replacement);
        assert_eq!(first.lookup(entry, "Mode").map(|(_, ty)| ty.kind), Some(ValueKind::Number));
        assert_eq!(second.lookup(entry, "Mode").map(|(_, ty)| ty.kind), expected);
    }

    #[cfg(feature = "build")]
    #[test]
    fn virtual_package_fs_resolves_multi_file_reexports_boundary_and_uncached_packages() {
        let missing_integrity = integrity(b"missing 1.0.0");
        let cached_integrity = integrity(b"cached 2.0.0");
        let pins = Pins::from_iter([
            (
                "missing".parse().unwrap(),
                Pin { version: "1.0.0".parse().unwrap(), integrity: missing_integrity },
            ),
            (
                "cached".parse().unwrap(),
                Pin { version: "2.0.0".parse().unwrap(), integrity: cached_integrity.clone() },
            ),
        ]);
        let cache = Cache::new("/cache");
        let cached_pkg_json =
            format!("{}/package.json", cache.package(&cached_integrity).path().display());
        let cached_pkg_dts =
            format!("{}/types.d.ts", cache.package(&cached_integrity).path().display());
        let fs = VirtualPackageFs::from_files([
            (
                "/lib/entry.d.ts",
                "export { Mode } from './sub/reexport.js';\n\
                 export { Secret } from '../outside/secret.js';\n\
                 export { MissingType } from 'missing';\n\
                 export { CachedType } from 'cached';\n",
            ),
            ("/lib/sub/reexport.d.ts", "export { Mode } from '../shared/types.js';\n"),
            ("/lib/shared/types.d.ts", "export type Mode = 'a' | 'b';\n"),
            ("/outside/secret.d.ts", "export type Secret = 'leak';\n"),
            (cached_pkg_json.as_str(), r#"{"name":"cached","types":"./types.d.ts"}"#),
            (cached_pkg_dts.as_str(), "export type CachedType = 'ok';\n"),
        ]);
        let scope = DeclarationSources {
            pins: Some(&pins),
            cache: Some(&cache),
            ..DeclarationSources::default()
        };
        let allocator = Allocator::default();
        let (decls, diagnostics) = declarations_with_fs(
            &allocator,
            PackageRoots { types: Path::new("/lib"), manifest: Path::new("/lib") },
            [PathBuf::from("/lib/entry.d.ts")],
            (&scope, &fs),
        );
        assert_eq!(
            diagnostics,
            [Diagnostic::MissingDependency {
                name: "missing".to_owned(),
                version: "1.0.0".to_owned(),
            }]
        );
        let entry = Path::new("/lib/entry.d.ts");
        assert!(decls.graph.declares(entry, "Mode", None));
        assert!(decls.graph.declares(entry, "CachedType", None));
        assert!(!decls.graph.declares(entry, "Secret", None));
        assert!(!decls.graph.declares(entry, "MissingType", None));
        assert!(decls.lookup(entry, "Mode").is_some());
        assert!(decls.lookup(entry, "CachedType").is_some());
        assert!(decls.lookup(entry, "Secret").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_file_paths_preserve_bytes_when_mapping_extensions() {
        let js = Path::new(OsStr::from_bytes(b"/lib/\xff/mod_\xfe.js"));
        let found = first_file_candidate(js);
        assert_eq!(found.as_os_str().as_bytes(), b"/lib/\xff/mod_\xfe.d.ts");
    }

    #[test]
    fn chunked_package_dist_root_entries_and_hashed_chunk_reexports_resolve_without_dist_dist() {
        let fs = VirtualPackageFs::from_files([
            (
                "/pkg/package.json",
                include_str!("../../../../tests/fixtures/chunked-package/package.json"),
            ),
            (
                "/pkg/dist/components/button/define.d.ts",
                include_str!(
                    "../../../../tests/fixtures/chunked-package/dist/components/button/define.d.ts"
                ),
            ),
            (
                "/pkg/dist/components/button.d.ts",
                include_str!(
                    "../../../../tests/fixtures/chunked-package/dist/components/button.d.ts"
                ),
            ),
            (
                "/pkg/dist/button-chunk-1a2b3c.d.ts",
                include_str!(
                    "../../../../tests/fixtures/chunked-package/dist/button-chunk-1a2b3c.d.ts"
                ),
            ),
            (
                "/pkg/dist/types/badge.d.ts",
                include_str!("../../../../tests/fixtures/chunked-package/dist/types/badge.d.ts"),
            ),
        ]);
        let pkg_json = fs.package_json(Path::new("/pkg")).unwrap();
        let scope = DeclarationSources {
            library: Some(Library { root: Path::new("/pkg"), package_json: &pkg_json.manifest }),
            ..DeclarationSources::default()
        };
        let manifest: crate::manifest::cem::Manifest = serde_json::from_value(serde_json::json!({
            "modules": [
                {"path": "dist/components/button.js"},
                {"path": "dist/components/button/define.js"},
                {"path": "dist/components/badge.js"}
            ]
        }))
        .unwrap();
        let types_dir = Path::new("/pkg/dist");
        let allocator = Allocator::default();
        let (decls, diagnostics) = declarations_with_fs(
            &allocator,
            PackageRoots { types: types_dir, manifest: types_dir },
            declarations::entries(types_dir, &manifest),
            (&scope, &fs),
        );
        assert_eq!(diagnostics, []);
        let button_entry = decls.graph.entry("dist/components/button.js");
        let define_entry = decls.graph.entry("dist/components/button/define.js");
        let badge_entry = decls.graph.entry("dist/components/badge.js");
        assert_eq!(button_entry, Path::new("/pkg/dist/components/button.d.ts"));
        assert_eq!(define_entry, Path::new("/pkg/dist/components/button/define.d.ts"));
        assert_eq!(badge_entry, Path::new("/pkg/dist/types/badge.d.ts"));
        assert_eq!(
            decls.graph.declaration_file(&define_entry, "AcmeButton").as_deref(),
            Some(Path::new("/pkg/dist/button-chunk-1a2b3c.d.ts"))
        );
        assert!(decls.lookup(&button_entry, "ButtonColor").is_some());
        assert!(decls.lookup(&button_entry, "ButtonAppearance").is_some());
        assert!(decls.lookup(&button_entry, "ButtonSize").is_some());
        assert!(decls.lookup(&button_entry, "ButtonType").is_some());
        assert!(decls.lookup(&badge_entry, "BadgeTone").is_some());
    }
}
