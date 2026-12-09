//! Resolving specifiers to declaration files via `oxc_resolver`: package.json
//! `exports`, the pins, the package cache and the boundary files may be read from.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use oxc_resolver::{
    FileMetadata, FileSystem, FileSystemOs, ResolveError, ResolveOptions, ResolverGeneric,
};
#[cfg(test)]
use sofi_types::exports::is_package_target;
use sofi_types::{
    exports::{BROWSER, reverse_export},
    pin::Pins,
};

#[cfg(feature = "packages")]
use super::Cache;
#[cfg(feature = "packages")]
use crate::Error;
use crate::{
    Diagnostic,
    manifest::declarations::{self, DeclarationFile, Declarations, Resolution, UncachedPackage},
};

/// Filesystem operations needed to discover and read `.d.ts` packages.
pub(crate) trait PackageFs {
    fn canonicalize(&self, path: &Path) -> Option<PathBuf>;
    fn is_file(&self, path: &Path) -> bool;
    fn read_to_string(&self, path: &Path) -> Option<String>;
    fn package_json(&mut self, root: &Path) -> Option<Arc<serde_json::Value>>;
    fn resolver_fs(&self) -> PackageResolverFs;

    fn real_file(&self, boundary: &Boundary, path: &Path) -> Option<PathBuf> {
        self.canonicalize(path).filter(|real| is_typescript(real) && within(&boundary.0, real))
    }
}

/// [`oxc_resolver::FileSystem`] adapter backed by either the OS filesystem or an
/// in-memory [`VirtualPackageFs`] snapshot in tests.
pub(crate) enum PackageResolverFs {
    Real,
    #[cfg(test)]
    Virtual(BTreeMap<PathBuf, String>),
}

impl FileSystem for PackageResolverFs {
    fn new() -> Self {
        Self::Real
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        match self {
            Self::Real => std::fs::read(path),
            #[cfg(test)]
            Self::Virtual(files) => files
                .get(&normalize_virtual_path(path))
                .map(|text| text.as_bytes().to_vec())
                .ok_or_else(not_found),
        }
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        match self {
            Self::Real => FileSystemOs::read_to_string(path),
            #[cfg(test)]
            Self::Virtual(files) => virtual_read_string(files, path),
        }
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        match self {
            Self::Real => FileSystemOs::metadata(path),
            #[cfg(test)]
            Self::Virtual(files) => virtual_metadata(files, path),
        }
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        match self {
            Self::Real => FileSystemOs::symlink_metadata(path),
            #[cfg(test)]
            Self::Virtual(files) => virtual_metadata(files, path),
        }
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        match self {
            Self::Real => FileSystemOs::read_link(path),
            #[cfg(test)]
            Self::Virtual(_) => Err(io::Error::from(io::ErrorKind::InvalidInput).into()),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        match self {
            Self::Real => std::fs::canonicalize(path),
            #[cfg(test)]
            Self::Virtual(files) => virtual_canonicalize(files, path),
        }
    }
}

#[cfg(test)]
fn not_found() -> io::Error {
    io::Error::from(io::ErrorKind::NotFound)
}

#[cfg(test)]
fn virtual_exists(files: &BTreeMap<PathBuf, String>, norm: &Path) -> (bool, bool) {
    let is_file = files.contains_key(norm);
    let is_dir = !is_file && (norm == Path::new("/") || files.keys().any(|f| f.starts_with(norm)));
    (is_file, is_dir)
}

#[cfg(test)]
fn virtual_read_string(files: &BTreeMap<PathBuf, String>, path: &Path) -> io::Result<String> {
    files.get(&normalize_virtual_path(path)).cloned().ok_or_else(not_found)
}

#[cfg(test)]
fn virtual_metadata(files: &BTreeMap<PathBuf, String>, path: &Path) -> io::Result<FileMetadata> {
    let norm = normalize_virtual_path(path);
    let (is_file, is_dir) = virtual_exists(files, &norm);
    if is_file || is_dir { Ok(FileMetadata::new(is_file, is_dir, false)) } else { Err(not_found()) }
}

#[cfg(test)]
fn virtual_canonicalize(files: &BTreeMap<PathBuf, String>, path: &Path) -> io::Result<PathBuf> {
    let norm = normalize_virtual_path(path);
    let (is_file, is_dir) = virtual_exists(files, &norm);
    (is_file || is_dir).then_some(norm).ok_or_else(not_found)
}

/// Real filesystem adapter that memoizes `package.json` reads per package root.
#[derive(Default)]
pub(crate) struct RealPackageFs {
    package_jsons: BTreeMap<PathBuf, Option<Arc<serde_json::Value>>>,
}

impl PackageFs for RealPackageFs {
    fn canonicalize(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn read_to_string(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn package_json(&mut self, root: &Path) -> Option<Arc<serde_json::Value>> {
        let path = root.join("package.json");
        let read = || crate::files::read::read_json(&path).map(Arc::new);
        self.package_jsons.entry(root.to_path_buf()).or_insert_with(read).as_ref().map(Arc::clone)
    }

    fn resolver_fs(&self) -> PackageResolverFs {
        PackageResolverFs::Real
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct VirtualPackageFs {
    files: BTreeMap<PathBuf, String>,
    package_jsons: BTreeMap<PathBuf, Option<Arc<serde_json::Value>>>,
}

#[cfg(test)]
impl VirtualPackageFs {
    pub(crate) fn new<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let files = files
            .into_iter()
            .map(|(path, content)| (normalize_virtual_path(Path::new(path)), content.to_owned()))
            .collect();
        Self { files, package_jsons: BTreeMap::new() }
    }
}

#[cfg(test)]
impl PackageFs for VirtualPackageFs {
    fn canonicalize(&self, path: &Path) -> Option<PathBuf> {
        let norm = normalize_virtual_path(path);
        (self.files.contains_key(&norm) || self.files.keys().any(|file| file.starts_with(&norm)))
            .then_some(norm)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.files.contains_key(&normalize_virtual_path(path))
    }

    fn read_to_string(&self, path: &Path) -> Option<String> {
        self.files.get(&normalize_virtual_path(path)).cloned()
    }

    fn package_json(&mut self, root: &Path) -> Option<Arc<serde_json::Value>> {
        let key = normalize_virtual_path(root);
        let files = &self.files;
        self.package_jsons
            .entry(key.clone())
            .or_insert_with(|| load_virtual_package_json(files, &key))
            .as_ref()
            .map(Arc::clone)
    }

    fn resolver_fs(&self) -> PackageResolverFs {
        PackageResolverFs::Virtual(self.files.clone())
    }
}

#[cfg(test)]
fn load_virtual_package_json(
    files: &BTreeMap<PathBuf, String>,
    key: &Path,
) -> Option<Arc<serde_json::Value>> {
    let text = files.get(&key.join("package.json"))?;
    serde_json::from_str(text).ok().map(Arc::new)
}

#[cfg(test)]
fn normalize_virtual_path(path: &Path) -> PathBuf {
    sofi_types::paths::normal(path)
}

type DtsResolver = ResolverGeneric<PackageResolverFs>;

fn build_dts_resolver(fs: PackageResolverFs) -> DtsResolver {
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
    ResolverGeneric::new_with_file_system(fs, options)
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
pub(crate) fn declarations(
    types_dir: &Path,
    manifest_dir: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
    scope: &DeclarationSources<'_>,
) -> (Declarations, Vec<Diagnostic>) {
    declarations_with_fs(
        PackageRoots { types: types_dir, manifest: manifest_dir },
        entries,
        scope,
        &mut RealPackageFs::default(),
    )
}

/// Like [`declarations`], backed by a caller-supplied [`PackageFs`].
pub(crate) fn declarations_with_fs<F: PackageFs>(
    roots: PackageRoots<'_>,
    entries: impl IntoIterator<Item = PathBuf>,
    scope: &DeclarationSources<'_>,
    fs: &mut F,
) -> (Declarations, Vec<Diagnostic>) {
    let boundary = Boundary::new(roots, scope.cache_npm(fs), fs);
    let resolver = build_dts_resolver(fs.resolver_fs());
    let mut loader = Loader { scope, boundary: &boundary, resolver: &resolver, fs };
    let entries: BTreeSet<_> = entries.into_iter().collect();
    let entry_fallbacks: BTreeMap<_, _> = entries
        .iter()
        .filter(|file| !loader.fs.is_file(file))
        .filter_map(|file| Some((file.clone(), fallback_entry(file, roots.types, &loader)?)))
        .collect();
    let package_entry = package_entry_file(scope.library.as_ref(), &boundary, &resolver, loader.fs);
    let frontier = entries
        .into_iter()
        .map(|file| entry_fallbacks.get(&file).cloned().unwrap_or(file))
        .chain(package_entry.clone())
        .collect();
    let files = collect_imports(&mut loader, BTreeMap::new(), frontier);
    let uncached_packages: BTreeSet<UncachedPackage> =
        files.values().flatten().flat_map(DeclarationFile::missing).cloned().collect();
    let declarations = Declarations::new(
        roots.types.to_path_buf(),
        files.into_iter().filter_map(|(file, module)| Some((file, module?))).collect(),
        scope.cache_npm(fs),
        fs.canonicalize(roots.types),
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
    (declarations, cache_diagnostics)
}

/// Modules by file; `None` for a file that could not be read.
type DeclarationFiles = BTreeMap<PathBuf, Option<DeclarationFile>>;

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
            let real_types = fs.canonicalize(types_dir)?;
            let real_root = fs.canonicalize(library_root)?;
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
    let exports = lib.package_json.get("exports")?;
    let prefix = relative_types_prefix(types_dir, lib.root, loader.fs);
    let prefixed = prefix.map(|dir| dir.join(rel));
    [Some(rel), prefixed.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(|path| path.to_str())
        .filter_map(js_equivalent)
        .filter_map(|js| reverse_export(exports, &format!("./{js}"), BROWSER))
        .find_map(|subpath| {
            resolve_package_subpath((loader.resolver, loader.boundary, loader.fs), lib, &subpath)
        })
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
    resolver: &'a DtsResolver,
    fs: &'a mut F,
}

/// `files` and the modules of `frontier` and, round by round, of the files
/// they link to. `None` marks a file that was tried and could not be read.
fn collect_imports<F: PackageFs>(
    loader: &mut Loader<'_, '_, F>,
    files: DeclarationFiles,
    frontier: BTreeSet<PathBuf>,
) -> DeclarationFiles {
    let done = std::iter::repeat(())
        .try_fold((files, frontier), |state, ()| read_frontier(loader, state.0, state.1));
    match done {
        ControlFlow::Break(all) | ControlFlow::Continue((all, _)) => all,
    }
}

/// One round of [`collect_imports`]: breaks with the result once `frontier` is empty,
/// else continues with the files the round links to. Iterative, so a long
/// chain of imports cannot overflow the stack.
fn read_frontier<F: PackageFs>(
    loader: &mut Loader<'_, '_, F>,
    files: DeclarationFiles,
    frontier: BTreeSet<PathBuf>,
) -> ControlFlow<DeclarationFiles, (DeclarationFiles, BTreeSet<PathBuf>)> {
    if frontier.is_empty() {
        return ControlFlow::Break(files);
    }
    let modules: Vec<(PathBuf, Option<DeclarationFile>)> = frontier
        .into_iter()
        .map(|file| {
            let module = read_module(loader, &file);
            (file, module)
        })
        .collect();
    let links: BTreeSet<PathBuf> = modules
        .iter()
        .filter_map(|(_, module)| module.as_ref())
        .flat_map(DeclarationFile::links)
        .cloned()
        .collect();
    let files = modules.into_iter().fold(files, |mut visited, (path, module)| {
        visited.entry(path).or_insert(module);
        visited
    });
    let next = links.into_iter().filter(|file| !files.contains_key(file)).collect();
    ControlFlow::Continue((files, next))
}

/// The names `file` declares, with its specifiers resolved. The one place a
/// `.d.ts` is read: a file outside the `boundary` is not.
fn read_module<F: PackageFs>(
    loader: &mut Loader<'_, '_, F>,
    file: &Path,
) -> Option<DeclarationFile> {
    let real = loader.fs.real_file(loader.boundary, file)?;
    let source = loader.fs.read_to_string(&real)?;
    let from = file.parent()?;
    Some(declarations::parse(&source, |specifier| {
        resolve(from, specifier, loader.scope, (loader.resolver, loader.boundary, loader.fs))
    }))
}

fn is_relative_specifier(specifier: &str) -> bool {
    [".", ".."].contains(&specifier) || specifier.starts_with("./") || specifier.starts_with("../")
}

fn abs_dir<F: PackageFs>(dir: &Path, fs: &F) -> Option<PathBuf> {
    fs.canonicalize(dir).or_else(|| std::path::absolute(dir).ok())
}

fn bounded_resolved<F: PackageFs>(
    resolved: Result<oxc_resolver::Resolution, ResolveError>,
    boundary: &Boundary,
    fs: &F,
) -> Option<PathBuf> {
    let candidate = resolved.ok()?.into_path_buf();
    fs.real_file(boundary, &candidate)
}

fn resolve<F: PackageFs>(
    from: &Path,
    specifier: &str,
    scope: &DeclarationSources<'_>,
    (resolver, boundary, fs): (&DtsResolver, &Boundary, &mut F),
) -> Resolution {
    if is_relative_specifier(specifier) || specifier.starts_with('#') {
        let found = abs_dir(from, fs)
            .and_then(|dir| bounded_resolved(resolver.resolve(&dir, specifier), boundary, fs));
        return found
            .map(Resolution::Found)
            .unwrap_or_else(|| Resolution::Nowhere(best_absent_candidate(from, specifier)));
    }
    let (name, subpath) = split_bare(specifier);
    if let Some(lib) = scope.library.as_ref()
        && lib.package_json.get("name").and_then(serde_json::Value::as_str) == Some(name)
    {
        return resolve_package_specifier((resolver, boundary, fs), lib, specifier, &subpath);
    }
    match scope.pinned_package_dir(name, fs) {
        Some(Ok(root)) => {
            resolve_cached_package((resolver, boundary, fs), &root, specifier, &subpath)
        }
        Some(Err(uncached)) => Resolution::NotCached(uncached),
        None => Resolution::Nowhere(None),
    }
}

fn resolve_cached_package<F: PackageFs>(
    (resolver, boundary, fs): (&DtsResolver, &Boundary, &mut F),
    root: &Path,
    specifier: &str,
    subpath: &str,
) -> Resolution {
    let Some(package_json) = fs.package_json(root) else {
        return Resolution::Nowhere(None);
    };
    let lib = Library { root, package_json: &package_json };
    resolve_package_specifier((resolver, boundary, fs), &lib, specifier, subpath)
}

fn resolve_package_specifier<F: PackageFs>(
    (resolver, boundary, fs): (&DtsResolver, &Boundary, &F),
    library: &Library<'_>,
    specifier: &str,
    subpath: &str,
) -> Resolution {
    let found = resolve_package_inner((resolver, boundary, fs), library, specifier, subpath);
    found
        .map(Resolution::Found)
        .unwrap_or_else(|| Resolution::Nowhere(best_package_absent(library, subpath)))
}

fn resolve_package_subpath<F: PackageFs>(
    (resolver, boundary, fs): (&DtsResolver, &Boundary, &F),
    library: &Library<'_>,
    subpath: &str,
) -> Option<PathBuf> {
    let bare = library.package_json.get("name").and_then(serde_json::Value::as_str).map(|name| {
        match subpath {
            "." => name.to_owned(),
            other => format!("{name}{}", other.trim_start_matches('.')),
        }
    });
    let via_name = bare
        .as_deref()
        .and_then(|spec| resolve_package_inner((resolver, boundary, fs), library, spec, subpath));
    via_name.or_else(|| {
        let dir = abs_dir(library.root, fs)?;
        bounded_resolved(resolver.resolve(&dir, subpath), boundary, fs)
    })
}

fn resolve_package_inner<F: PackageFs>(
    (resolver, boundary, fs): (&DtsResolver, &Boundary, &F),
    library: &Library<'_>,
    specifier: &str,
    subpath: &str,
) -> Option<PathBuf> {
    let dir = abs_dir(library.root, fs)?;
    let has_exports = library.package_json.get("exports").is_some();
    if has_exports
        && let Some(pkg_name) = library.package_json.get("name").and_then(serde_json::Value::as_str)
        && let Some(path) = resolve_with_package_name(
            (resolver, boundary, fs),
            &dir,
            pkg_name,
            (specifier, subpath),
        )
    {
        return Some(path);
    }
    if has_exports && subpath != "." {
        return None;
    }
    bounded_resolved(resolver.resolve(&dir, subpath), boundary, fs)
}

fn resolve_with_package_name<F: PackageFs>(
    (resolver, boundary, fs): (&DtsResolver, &Boundary, &F),
    dir: &Path,
    pkg_name: &str,
    (specifier, subpath): (&str, &str),
) -> Option<PathBuf> {
    let (spec_name, _) = split_bare(specifier);
    let mapped_spec = if spec_name == pkg_name {
        specifier.to_owned()
    } else if subpath == "." {
        pkg_name.to_owned()
    } else {
        format!("{pkg_name}{}", subpath.trim_start_matches('.'))
    };
    bounded_resolved(resolver.resolve(dir, &mapped_spec), boundary, fs)
}

fn best_absent_candidate(from: &Path, specifier: &str) -> Option<PathBuf> {
    is_relative_specifier(specifier).then(|| first_file_candidate(&from.join(specifier)))
}

fn best_package_absent(library: &Library<'_>, subpath: &str) -> Option<PathBuf> {
    if subpath == "." {
        return ["types", "typings"]
            .into_iter()
            .find_map(|key| library.package_json.get(key)?.as_str())
            .map(|t| first_file_candidate(&library.root.join(t.trim_start_matches("./"))));
    }
    library
        .package_json
        .get("exports")
        .is_none()
        .then(|| first_file_candidate(&library.root.join(subpath.trim_start_matches("./"))))
}

fn first_file_candidate(path: &Path) -> PathBuf {
    declaration_of(path)
        .or_else(|| is_typescript(path).then(|| path.to_path_buf()))
        .unwrap_or_else(|| append_suffix(path, ".d.ts"))
}

/// The library being read: its directory and its package.json.
pub(crate) struct Library<'a> {
    pub(crate) root: &'a Path,
    pub(crate) package_json: &'a serde_json::Value,
}

/// What a bare specifier resolves against: the library and its pins.
pub(crate) struct DeclarationSources<'a> {
    pub(crate) library: Option<Library<'a>>,
    /// The packages of the library's tree.
    pub(crate) pins: Option<&'a Pins>,
    /// The cache; none when there is no home to put one in.
    #[cfg(feature = "packages")]
    pub(crate) cache: Option<&'a Cache>,
}

impl DeclarationSources<'_> {
    #[cfg(feature = "packages")]
    fn cache_npm<F: PackageFs>(&self, fs: &F) -> Option<PathBuf> {
        self.cache.and_then(|cache| fs.canonicalize(&cache.npm()))
    }

    #[cfg(not(feature = "packages"))]
    fn cache_npm<F: PackageFs>(&self, _fs: &F) -> Option<PathBuf> {
        None
    }

    /// The cache directory of the version pinned for `name`, or that version
    /// when the cache lacks it; `None` when `name` is not pinned.
    fn pinned_package_dir<F: PackageFs>(
        &self,
        name: &str,
        fs: &F,
    ) -> Option<Result<PathBuf, UncachedPackage>> {
        let pin = self.pins?.get(name)?;
        #[cfg(feature = "packages")]
        let dir = self.cache.map(|cache| cache.package(&pin.integrity).path().to_path_buf());
        #[cfg(not(feature = "packages"))]
        let dir: Option<PathBuf> = None;
        let cached_dir = dir.clone().filter(|dir| fs.is_file(&dir.join("package.json")));
        Some(cached_dir.ok_or_else(|| UncachedPackage {
            name: name.to_owned(),
            version: pin.version.to_string(),
            dir,
        }))
    }
}

/// Appends `suffix` to `path` without UTF-8 conversion.
fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Maps `.js`, `.mjs`, `.cjs`, and non-declaration `.ts` extensions to their
/// declaration file without touching non-UTF-8 path bytes.
fn declaration_of(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.as_encoded_bytes();
    if name.ends_with(b".d.ts") || name.ends_with(b".d.mts") || name.ends_with(b".d.cts") {
        return None;
    }
    let ext = match path.extension().and_then(OsStr::to_str)? {
        "js" | "ts" => "d.ts",
        "mjs" => "d.mts",
        "cjs" => "d.cts",
        _ => return None,
    };
    Some(path.with_extension(ext))
}

/// The package name and the subpath (`.` or `./sub`) of a bare `specifier`.
fn split_bare(specifier: &str) -> (&str, String) {
    // A scoped name is `@scope/name`, so its subpath starts at the second `/`.
    let split = if specifier.starts_with('@') {
        specifier.match_indices('/').nth(1).map(|(at, _)| at)
    } else {
        specifier.find('/')
    };
    split
        .map(|at| {
            let (name, rest) = specifier.split_at_checked(at).unwrap_or((specifier, ""));
            (name, format!(".{rest}"))
        })
        .unwrap_or_else(|| (specifier, ".".to_owned()))
}

fn package_entry_file<F: PackageFs>(
    library: Option<&Library<'_>>,
    boundary: &Boundary,
    resolver: &DtsResolver,
    fs: &F,
) -> Option<PathBuf> {
    let lib = library?;
    resolve_package_subpath((resolver, boundary, fs), lib, ".")
        .filter(|candidate| fs.real_file(boundary, candidate).is_some())
}

/// Where the packages of the library's tree come from: the [`Cache`] and
/// the pins given to [`Elements::pins`](crate::Elements::pins), else those
/// of `sofi.toml`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Packages<'a> {
    #[cfg(feature = "packages")]
    pub(crate) cache: Option<&'a Cache>,
    pub(crate) pins: Option<&'a Pins>,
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
                .filter_map(|root| fs.canonicalize(&root))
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

/// The files under the package directory `dir`, as paths inside it; a
/// directory that cannot be read is an error naming it.
#[cfg(feature = "packages")]
pub(crate) fn files_in(root: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut stack = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(dir) = stack.pop() {
        let (subdirs, entries) = scan_dir(root, &dir)?;
        stack.extend(subdirs);
        files.extend(entries);
    }
    Ok(files)
}

#[cfg(feature = "packages")]
enum DirItem {
    Subdir(PathBuf),
    File(PathBuf),
}

#[cfg(feature = "packages")]
fn classify_entry(
    root: &Path,
    entry: io::Result<std::fs::DirEntry>,
    unread: &impl Fn(io::Error) -> Error,
) -> Result<Option<DirItem>, Error> {
    let entry = entry.map_err(unread)?;
    let kind = entry.file_type().map_err(unread)?;
    if !sofi_types::package_json::ordinary_package_name(&entry.file_name(), kind.is_dir()) {
        return Ok(None);
    }
    if kind.is_dir() {
        return Ok(Some(DirItem::Subdir(entry.path())));
    }
    Ok(kind
        .is_file()
        .then(|| entry.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .flatten()
        .map(DirItem::File))
}

/// Reads one directory `dir`, returning subdirectories to recurse into and
/// ordinary files relative to `root`.
#[cfg(feature = "packages")]
fn scan_dir(root: &Path, dir: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), Error> {
    let unread = |source| Error::Read { path: dir.to_path_buf(), source };
    let items: Vec<DirItem> = std::fs::read_dir(dir)
        .map_err(&unread)?
        .filter_map(|entry| classify_entry(root, entry, &unread).transpose())
        .collect::<Result<_, _>>()?;
    let (subdirs, files): (Vec<_>, Vec<_>) =
        items.into_iter().partition(|item| matches!(item, DirItem::Subdir(_)));
    let path_of = |item| match item {
        DirItem::Subdir(path) | DirItem::File(path) => path,
    };
    Ok((subdirs.into_iter().map(path_of).collect(), files.into_iter().map(path_of).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "packages")]
    use crate::test_support::integrity;
    use rstest::rstest;
    #[cfg(feature = "packages")]
    use sofi_types::pin::Pin;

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

    #[cfg(feature = "packages")]
    #[test]
    fn a_cached_package_counts_only_under_the_integrity_the_lock_names() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package_json = |into: &Path| std::fs::write(into.join("package.json"), "{}");
        let real = integrity(b"lit 3.3.1");
        cache.package(&integrity(b"evil")).store(package_json).unwrap();
        let pin = Pin { version: "3.3.1".parse().unwrap(), integrity: real.clone() };
        let pins = Pins::from_iter([("lit".parse().unwrap(), pin)]);
        let scope = DeclarationSources { library: None, pins: Some(&pins), cache: Some(&cache) };

        let dir = cache.package(&real);
        let uncached = UncachedPackage {
            name: "lit".to_owned(),
            version: "3.3.1".to_owned(),
            dir: Some(dir.path().to_path_buf()),
        };
        assert_eq!(scope.pinned_package_dir("lit", &RealPackageFs::default()), Some(Err(uncached)));
        dir.store(package_json).unwrap();
        assert_eq!(
            scope.pinned_package_dir("lit", &RealPackageFs::default()),
            Some(Ok(dir.path().to_path_buf()))
        );
    }

    #[cfg(feature = "packages")]
    #[test]
    fn a_package_directory_that_cannot_be_listed_is_an_error_naming_it() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("gone");

        let error = files_in(&gone).unwrap_err();

        assert_eq!(error.to_string(), format!("cannot read {}", gone.display()));
    }

    fn resolve_in_virtual(
        files: &[(&str, &str)],
        from: &str,
        specifier: &str,
        package_json: Option<&serde_json::Value>,
    ) -> Option<PathBuf> {
        let mut fs = VirtualPackageFs::new(files.iter().copied());
        let resolver = build_dts_resolver(fs.resolver_fs());
        let boundary = Boundary(vec![PathBuf::from("/lib"), PathBuf::from("/a")]);
        let library = package_json.map(|pj| Library { root: Path::new("/lib"), package_json: pj });
        let scope = DeclarationSources {
            library,
            pins: None,
            #[cfg(feature = "packages")]
            cache: None,
        };
        match resolve(Path::new(from), specifier, &scope, (&resolver, &boundary, &mut fs)) {
            Resolution::Found(path) => Some(path),
            Resolution::NotCached(_) | Resolution::Nowhere(_) => None,
        }
    }

    #[test]
    fn relative_extension_and_exports_rules_resolve_via_oxc_resolver() {
        let pkg = serde_json::json!({"name": "kit"});
        let pkg_str = pkg.to_string();
        let files = [
            ("/lib/package.json", pkg_str.as_str()),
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
        assert_eq!(resolve_in_virtual(&files, "/lib", "lit", None), None);
        assert_eq!(resolve_in_virtual(&files, "/lib/src", "lit", Some(&pkg)), None);
        assert_eq!(resolve_in_virtual(&files, "/lib/src", "kit-other", Some(&pkg)), None);
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", "kit/a.js", Some(&pkg)),
            Some(PathBuf::from("/lib/a.d.ts"))
        );
    }

    #[test]
    fn the_bare_name_resolves_through_the_first_exports_condition_it_accepts() {
        let package_json = serde_json::json!({
            "name": "kit",
            "types": "old.d.ts",
            "exports": {".": {"import": {"types": "./t.d.ts", "default": "./i.js"}, "default": "./d.js"}}
        });
        let pkg_str = package_json.to_string();
        let files =
            [("/lib/package.json", pkg_str.as_str()), ("/lib/t.d.ts", ""), ("/lib/old.d.ts", "")];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", "kit", Some(&package_json)),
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
        let package_json = serde_json::json!({
            "name": "@s/kit",
            "exports": {
                "./*": "./any/*.d.ts",
                "./ui/*.js": {"types": "./ui/*.d.ts"},
                "./x": "./x.d.ts"
            }
        });
        let pkg_str = package_json.to_string();
        let files = [
            ("/lib/package.json", pkg_str.as_str()),
            ("/lib/ui/a.d.ts", ""),
            ("/lib/x.d.ts", ""),
            ("/lib/any/y.d.ts", ""),
        ];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", specifier, Some(&package_json)),
            Some(PathBuf::from(expected))
        );
    }

    #[test]
    fn exports_conditions_resolve_by_key_order_not_by_condition_order() {
        let exports = serde_json::json!({
            "./a": {"import": "./a.mjs", "browser": "./a.js"},
            "./b": {"browser": "./b.js", "import": "./b.mjs"}
        });
        assert_eq!(reverse_export(&exports, "./a.mjs", BROWSER), Some("./a".to_owned()));
        assert_eq!(reverse_export(&exports, "./a.js", BROWSER), None);
        assert_eq!(reverse_export(&exports, "./b.js", BROWSER), Some("./b".to_owned()));
        assert_eq!(reverse_export(&exports, "./b.mjs", BROWSER), None);
        let package_json = serde_json::json!({
            "name": "kit",
            "exports": {".": {"default": "./d.d.ts", "types": "./t.d.ts"}}
        });
        let pkg_str = package_json.to_string();
        let files =
            [("/lib/package.json", pkg_str.as_str()), ("/lib/d.d.ts", ""), ("/lib/t.d.ts", "")];
        assert_eq!(
            resolve_in_virtual(&files, "/lib/src", "kit", Some(&package_json)),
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

    #[cfg(feature = "packages")]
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
        let mut fs = VirtualPackageFs::new([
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
        let scope = DeclarationSources { library: None, pins: Some(&pins), cache: Some(&cache) };
        let (decls, diagnostics) = declarations_with_fs(
            PackageRoots { types: Path::new("/lib"), manifest: Path::new("/lib") },
            [PathBuf::from("/lib/entry.d.ts")],
            &scope,
            &mut fs,
        );
        assert_eq!(
            diagnostics,
            [Diagnostic::MissingDependency {
                name: "missing".to_owned(),
                version: "1.0.0".to_owned(),
            }]
        );
        let entry = Path::new("/lib/entry.d.ts");
        assert!(decls.declares(entry, "Mode", None));
        assert!(decls.declares(entry, "CachedType", None));
        assert!(!decls.declares(entry, "Secret", None));
        assert!(!decls.declares(entry, "MissingType", None));
        assert!(lookup_in_entry(&decls, entry, "Mode").is_some());
        assert!(lookup_in_entry(&decls, entry, "CachedType").is_some());
        assert!(lookup_in_entry(&decls, entry, "Secret").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_file_paths_preserve_bytes_when_mapping_extensions() {
        use std::os::unix::ffi::OsStrExt;
        let js = Path::new(OsStr::from_bytes(b"/lib/\xff/mod_\xfe.js"));
        let found = first_file_candidate(js);
        assert_eq!(found.as_os_str().as_bytes(), b"/lib/\xff/mod_\xfe.d.ts");
    }

    fn lookup_in_entry(
        decls: &Declarations,
        entry: &Path,
        name: &str,
    ) -> Option<declarations::ResolvedType> {
        use declarations::{Chain, Namespace};
        let chain = Chain {
            file: entry,
            name,
            arguments: &[],
            parent: None,
            namespace: Namespace::Lexical,
        };
        decls.lookup(&chain, &crate::model::TypeLookup::new(decls, entry, &[]))
    }

    #[test]
    fn tsdown_dist_root_entries_and_hashed_chunk_reexports_resolve_without_dist_dist() {
        let mut fs = VirtualPackageFs::new([
            (
                "/pkg/package.json",
                r#"{
                    "name": "@acme/wc",
                    "customElements": "./dist/custom-elements.json",
                    "exports": {
                        "./components/button": "./dist/components/button.js",
                        "./components/button/define": "./dist/components/button/define.js",
                        "./components/badge": {
                            "types": "./dist/types/badge.d.ts",
                            "import": "./dist/components/badge.js"
                        }
                    }
                }"#,
            ),
            (
                "/pkg/dist/components/button/define.d.ts",
                "import { t as TuiButton } from \"../../button.component-BO0WCQeq.js\";\n\
                 declare global { interface HTMLElementTagNameMap { 'tui-button': TuiButton; } }\n",
            ),
            (
                "/pkg/dist/components/button.d.ts",
                "import { a as ButtonType, i as ButtonSize, n as ButtonAppearance, r as ButtonColor, t as TuiButton } from \"../button.component-BO0WCQeq.js\";\n\
                 export { type ButtonAppearance, type ButtonColor, type ButtonSize, type ButtonType, TuiButton };\n",
            ),
            (
                "/pkg/dist/button.component-BO0WCQeq.d.ts",
                "type ButtonColor = 'brand' | 'dark';\n\
                 type ButtonAppearance = 'default' | 'outlined';\n\
                 type ButtonSize = 'l' | 'm';\n\
                 type ButtonType = 'button' | 'submit';\n\
                 declare class TuiButton {}\n\
                 export { ButtonType as a, ButtonSize as i, ButtonAppearance as n, ButtonColor as r, TuiButton as t };\n",
            ),
            ("/pkg/dist/types/badge.d.ts", "export type BadgeTone = 'neutral' | 'accent';\n"),
        ]);
        let pkg_json = fs.package_json(Path::new("/pkg")).unwrap();
        let scope = DeclarationSources {
            library: Some(Library { root: Path::new("/pkg"), package_json: &pkg_json }),
            pins: None,
            #[cfg(feature = "packages")]
            cache: None,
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
        let (decls, diagnostics) = declarations_with_fs(
            PackageRoots { types: types_dir, manifest: types_dir },
            declarations::entries(types_dir, &manifest),
            &scope,
            &mut fs,
        );
        assert_eq!(diagnostics, []);
        let button_entry = decls.entry("dist/components/button.js");
        let define_entry = decls.entry("dist/components/button/define.js");
        let badge_entry = decls.entry("dist/components/badge.js");
        assert_eq!(button_entry, Path::new("/pkg/dist/components/button.d.ts"));
        assert_eq!(define_entry, Path::new("/pkg/dist/components/button/define.d.ts"));
        assert_eq!(badge_entry, Path::new("/pkg/dist/types/badge.d.ts"));
        assert_eq!(
            decls.declaration_file(&define_entry, "TuiButton").as_deref(),
            Some(Path::new("/pkg/dist/button.component-BO0WCQeq.d.ts"))
        );
        assert!(lookup_in_entry(&decls, &button_entry, "ButtonColor").is_some());
        assert!(lookup_in_entry(&decls, &button_entry, "ButtonAppearance").is_some());
        assert!(lookup_in_entry(&decls, &button_entry, "ButtonSize").is_some());
        assert!(lookup_in_entry(&decls, &button_entry, "ButtonType").is_some());
        assert!(lookup_in_entry(&decls, &badge_entry, "BadgeTone").is_some());
    }
}
