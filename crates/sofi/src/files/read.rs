//! Reading the inputs of a run: the manifest, the package.json next to it,
//! the pins and the declaration files its types come from.
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use oxc_allocator::Allocator;
use sofi_types::{
    codegen::{Diagnostic, Error, Input},
    pin::Pins,
};
#[cfg(feature = "build")]
use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::Pin,
};

#[cfg(feature = "build")]
use crate::glob::matches_glob;
#[cfg(feature = "build")]
use crate::used::{SourceFile, SourceKind};
#[cfg(feature = "build")]
use crate::{
    build_host::env_path,
    packages::{Cache, locked_pins},
};
use crate::{
    manifest::{
        cem::Manifest,
        declarations::{self, LoadedDeclarations},
    },
    packages::exports::{
        self, DeclarationSources, Library, ManifestCache, PackageSource, Packages, dir_or_here,
    },
};

pub(crate) fn text(path: &Path) -> io::Result<String> {
    oxc_resolver::FileSystemOs::validate_string(crate::files::bounded::read_text_bytes(path)?)
}

/// What [`Elements::generate`](crate::Elements::generate) reads.
pub(crate) struct Inputs<'a> {
    /// Portable label for the manifest in generated file headers.
    pub(crate) source: String,
    /// The primary source and its reachable declaration graph.
    pub(crate) manifest: LoadedManifest<'a>,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PackageJson>,
    /// CSS source files read for `pub mod tokens`.
    pub(crate) tokens_css: Vec<String>,
    /// Inputs to track besides the manifest and its package.json, including absent paths.
    pub(crate) tracked: Vec<Input>,
}

/// A manifest that parsed, with what depends on it.
pub(crate) enum ElementSource {
    Cem(Manifest),
    TagMap,
}

pub(crate) struct LoadedManifest<'a> {
    pub(crate) manifest: ElementSource,
    /// The `.d.ts` files the manifest's types come from.
    pub(crate) declarations: LoadedDeclarations<'a>,
    /// Locked packages the cache lacks, reported once generation ran.
    pub(crate) cache_diagnostics: Vec<Diagnostic>,
}

/// A package.json that was read, parsed once.
pub(crate) struct PackageJson {
    /// Where it is, relative to the manifest's directory as the manifest's
    /// path was given.
    pub(crate) path: PathBuf,
    /// The document, or what the JSON parser says about it.
    pub(crate) value: serde_json::Result<Arc<PackageSource>>,
}

fn empty_declarations() -> LoadedDeclarations<'static> {
    LoadedDeclarations {
        graph: declarations::Declarations::new(PathBuf::new(), BTreeMap::new(), None, None),
        modules: BTreeMap::new(),
    }
}

#[cfg(test)]
pub(crate) fn fixture(json: &str) -> Result<Inputs<'static>, Error> {
    let source = String::from("custom-elements.json");
    let manifest = serde_json::from_str(json)
        .map_err(|error| Error::Json { path: PathBuf::from(&source), source: error })?;
    Ok(Inputs {
        source,
        manifest: LoadedManifest {
            manifest: ElementSource::Cem(manifest),
            declarations: empty_declarations(),
            cache_diagnostics: Vec::new(),
        },
        package_json: None,
        tokens_css: Vec::new(),
        tracked: Vec::new(),
    })
}

/// The manifest, the package.json next to it (when readable) and the
/// directory of `.d.ts` files.
pub(crate) fn inputs<'a>(
    (allocator, manifest): (&'a Allocator, &Path),
    (types, tokens): (Option<&Path>, &[PathBuf]),
    packages: Packages<'_>,
    projection: crate::model::from_manifest::Projection,
) -> Result<Inputs<'a>, Error> {
    #[cfg(feature = "build")]
    let cache = packages.cache.cloned().or_else(Cache::user);
    let tag_map = manifest.to_str().is_some_and(declarations::is_declaration_path);
    let manifest_dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    // A leading `..` of a relative path is not a place on its own, so the paths
    // that reach it are absolute.
    let absolute = |path: &Path| {
        crate::files::bounded::absolute(dir_or_here(path))
            .map_err(|source| Error::Read { path: path.to_path_buf(), source })
    };
    let absolute_manifest_dir = absolute(&manifest_dir)?;
    let library_package_json = owning_package_json(manifest, packages.manifests)?;
    let source_label = portable_source(
        manifest,
        #[cfg(feature = "build")]
        cache.as_ref(),
        library_package_json.as_ref(),
    );
    // The types sit relative to a package.json next to the manifest only.
    let adjacent = library_package_json
        .as_ref()
        .filter(|(path, _)| *path == manifest.with_file_name("package.json"))
        .and_then(|(_, value)| value.as_ref().ok())
        .and_then(|source| source.manifest.types.as_deref());
    let types_dir =
        types.map(absolute).unwrap_or_else(|| Ok(types_dir(adjacent, &absolute_manifest_dir)))?;
    // The pins are the ones given, else the `[pins]` of the sofi.lock of the
    // package a build script runs for, as cargo reads the Cargo.lock there;
    // outside a build script there is no such package.
    #[cfg(feature = "build")]
    let config = match packages.pins {
        Some(_) => None,
        None => {
            env_path("CARGO_MANIFEST_DIR").map(|root| locked_pins(&root)).transpose()?.flatten()
        }
    };
    #[cfg(not(feature = "build"))]
    let config: Option<(PathBuf, Pins)> = None;
    let pins = packages.pins.or_else(|| config.as_ref().map(|(_, pins)| pins));
    #[cfg(feature = "build")]
    let paths = InputPaths::new(&manifest_dir, cache.as_ref(), pins);
    #[cfg(not(feature = "build"))]
    let paths = InputPaths::new(&manifest_dir);
    let library_root =
        library_package_json.as_ref().and_then(|(path, _)| absolute(path.parent()?).ok());
    let (library, manifests) =
        with_library(packages.manifests, library_root.as_deref(), library_package_json.as_ref());
    let manifest_inputs = if tag_map {
        let root = library_root.as_deref().unwrap_or(&absolute_manifest_dir);
        // Type-map inference follows only this package, never the surrounding cache.
        let local = DeclarationSources {
            entry: exports::Entry::Explicit,
            library,
            manifests,
            ..DeclarationSources::default()
        };
        let (declarations, cache_diagnostics) = exports::declarations(
            allocator,
            exports::PackageRoots { types: root, manifest: root },
            [crate::files::bounded::canonicalize(manifest)
                .map_err(|source| Error::Read { path: manifest.to_owned(), source })?],
            &local,
        )?;
        LoadedManifest { manifest: ElementSource::TagMap, declarations, cache_diagnostics }
    } else {
        let scope = DeclarationSources {
            entry: exports::Entry::Sidecars,
            library,
            pins,
            manifests,
            #[cfg(feature = "build")]
            cache: cache.as_ref(),
        };
        let roots = exports::PackageRoots { types: &types_dir, manifest: &absolute_manifest_dir };
        load_cem((allocator, manifest), roots, &scope, projection)?
    };
    let package_json = library_package_json.map(|(path, value)| {
        let real = crate::files::bounded::canonicalize(&path).ok();
        let path = paths.project_path(path, real.as_deref());
        PackageJson { path, value }
    });
    let absent = absent_inputs(manifest, &manifest_inputs);
    let tokens_css = tokens
        .iter()
        .map(|path| text(path).map_err(|source| Error::Read { path: path.clone(), source }))
        .collect::<Result<Vec<_>, _>>()?;
    let tracked = manifest_inputs
        .declarations
        .graph
        .read_files()
        .into_iter()
        .chain(config.iter().map(|(path, _)| path.clone()))
        .map(|file| paths.input(file))
        .chain(tokens.iter().map(|path| Input::Project { path: path.clone() }))
        .chain(absent)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(Inputs {
        source: source_label,
        manifest: manifest_inputs,
        package_json,
        tokens_css,
        tracked,
    })
}

fn load_cem<'a>(
    (allocator, manifest): (&'a Allocator, &Path),
    roots: exports::PackageRoots<'_>,
    scope: &DeclarationSources<'_>,
    projection: crate::model::from_manifest::Projection,
) -> Result<LoadedManifest<'a>, Error> {
    let source =
        text(manifest).map_err(|source| Error::Read { path: manifest.to_owned(), source })?;
    let cem = serde_json::from_str::<Manifest>(&source)
        .map_err(|source| Error::Json { path: manifest.to_owned(), source })?;
    let (declarations, cache_diagnostics) = match projection {
        crate::model::from_manifest::Projection::Specifiers => (empty_declarations(), Vec::new()),
        crate::model::from_manifest::Projection::Bindings => exports::declarations(
            allocator,
            roots,
            declarations::entries(roots.types, &cem),
            scope,
        )?,
    };
    Ok(LoadedManifest { manifest: ElementSource::Cem(cem), declarations, cache_diagnostics })
}

fn absent_inputs<'a>(
    manifest: &Path,
    manifest_inputs: &'a LoadedManifest<'_>,
) -> impl Iterator<Item = Input> + 'a {
    let adjacent_path = manifest.with_file_name("package.json");
    manifest_inputs
        .declarations
        .graph
        .absent_files()
        .cloned()
        .chain(crate::files::bounded::metadata(&adjacent_path).is_err().then_some(adjacent_path))
        .map(|path| Input::Absent { path })
}

/// Replaces a machine-specific cache path with a portable `<pkg>@<ver>/<rel>` label.
fn portable_source(
    manifest: &Path,
    #[cfg(feature = "build")] cache: Option<&Cache>,
    package_json: Option<&PackageDocument>,
) -> String {
    let Some(rel) = cached_manifest_path(
        manifest,
        #[cfg(feature = "build")]
        cache,
    ) else {
        return manifest.display().to_string();
    };
    let pkg = package_json.and_then(|(_, res)| res.as_ref().ok()).map(|source| &source.manifest);
    let name = pkg.and_then(|v| v.name.as_ref());
    let version = pkg.and_then(|v| v.version.as_ref());
    let label = match (name, version) {
        (Some(name), Some(version)) => Some(format!("{name}@{version}")),
        (Some(name), None) => Some(name.to_string()),
        (None, _) => None,
    };
    match (label, rel.is_empty()) {
        (Some(label), false) => format!("{label}/{rel}"),
        (Some(label), true) => label,
        (None, false) => rel,
        (None, true) => manifest
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| "custom-elements.json".to_owned()),
    }
}

fn cached_manifest_path(
    manifest: &Path,
    #[cfg(feature = "build")] cache: Option<&Cache>,
) -> Option<String> {
    if manifest.is_relative() {
        return None;
    }
    #[cfg(feature = "build")]
    {
        cache
            .and_then(|cache| npm_cache_path(manifest, &cache.npm()))
            .or_else(|| npm_layout_path(manifest))
    }
    #[cfg(not(feature = "build"))]
    {
        npm_layout_path(manifest)
    }
}

#[cfg(feature = "build")]
fn npm_cache_path(manifest: &Path, npm_dir: &Path) -> Option<String> {
    let under = manifest.strip_prefix(npm_dir).ok().map(Path::to_path_buf).or_else(|| {
        let real_manifest = crate::files::bounded::canonicalize(manifest).ok()?;
        let real_npm = crate::files::bounded::canonicalize(npm_dir).ok()?;
        real_manifest.strip_prefix(real_npm).ok().map(Path::to_path_buf)
    })?;
    let mut parts = under.components();
    let _alg = parts.next()?;
    let _hex = parts.next()?;
    Some(slashed_components(parts))
}

fn npm_layout_path(manifest: &Path) -> Option<String> {
    let parts: Vec<_> = manifest.components().collect();
    let idx = parts.windows(3).position(is_npm_cache_triple)?;
    Some(slashed_components(parts.get(idx + 3..)?.iter().copied()))
}

fn is_npm_cache_triple(window: &[std::path::Component<'_>]) -> bool {
    let [
        std::path::Component::Normal(npm),
        std::path::Component::Normal(alg),
        std::path::Component::Normal(hex),
    ] = window
    else {
        return false;
    };
    let is_alg = alg.to_str().is_some_and(|s| matches!(s, "sha512" | "sha256" | "sha384" | "sha1"));
    let is_hex =
        hex.to_str().is_some_and(|s| s.len() >= 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    *npm == "npm" && is_alg && is_hex
}

fn slashed_components<'a>(parts: impl Iterator<Item = std::path::Component<'a>>) -> String {
    parts.filter_map(normal_segment).collect::<Vec<_>>().join("/")
}

fn normal_segment(part: std::path::Component<'_>) -> Option<&str> {
    let std::path::Component::Normal(seg) = part else {
        return None;
    };
    seg.to_str()
}

/// How a run names the files it read, so its report holds no path of the
/// machine it ran on: a file of a cached package by the package, any other
/// relative to the manifest's directory as the manifest's path was given.
struct InputPaths {
    /// The manifest's directory as given.
    manifest_dir: PathBuf,
    /// The manifest's directory, canonical.
    canonical_manifest_dir: Option<PathBuf>,
    /// The canonical directory of each pinned package the cache holds, with
    /// the package: the directory is named by the digest, not the package.
    packages: Vec<(PathBuf, Input)>,
}

impl InputPaths {
    #[cfg(feature = "build")]
    fn new(manifest_dir: &Path, cache: Option<&Cache>, pins: Option<&Pins>) -> Self {
        let packages = cache
            .zip(pins)
            .into_iter()
            .flat_map(|(cache, pins)| pins.iter().filter_map(|entry| cached_input(cache, entry)))
            .collect();
        Self {
            manifest_dir: manifest_dir.to_path_buf(),
            canonical_manifest_dir: crate::files::bounded::canonicalize(dir_or_here(manifest_dir))
                .ok(),
            packages,
        }
    }

    #[cfg(not(feature = "build"))]
    fn new(manifest_dir: &Path) -> Self {
        Self {
            manifest_dir: manifest_dir.to_path_buf(),
            canonical_manifest_dir: crate::files::bounded::canonicalize(dir_or_here(manifest_dir))
                .ok(),
            packages: Vec::new(),
        }
    }

    /// `file` as a run reports it.
    fn input(&self, file: PathBuf) -> Input {
        let real = crate::files::bounded::canonicalize(&file).ok();
        real.as_deref()
            .and_then(|real| self.packages.iter().find(|(dir, _)| real.starts_with(dir)))
            .map(|(_, input)| input.clone())
            .unwrap_or_else(|| Input::Project { path: self.project_path(file, real.as_deref()) })
    }

    /// `file` relative to the manifest's directory as given; as it is when
    /// that directory was given absolute.
    fn project_path(&self, file: PathBuf, real: Option<&Path>) -> PathBuf {
        self.canonical_manifest_dir
            .as_deref()
            .filter(|_| self.manifest_dir.is_relative())
            .zip(real)
            .and_then(|(dir, real)| relative(dir, real))
            .map(|path| self.manifest_dir.join(path))
            .unwrap_or(file)
    }
}

/// The canonical directory the `cache` holds `pin` in, with the package, when
/// it is there.
#[cfg(feature = "build")]
fn cached_input(cache: &Cache, (name, pin): (&PackageName, &Pin)) -> Option<(PathBuf, Input)> {
    let package = cache.package(&pin.integrity);
    if !package.exists() {
        return None;
    }
    let dir = crate::files::bounded::canonicalize(package.path()).ok()?;
    Some((dir, Input::Cached { id: PackageId::from((name, pin)) }))
}

/// The path from `dir` to `file`, both canonical: `..` up to the first
/// directory above `dir` that holds `file`, then down.
fn relative(dir: &Path, file: &Path) -> Option<PathBuf> {
    dir.ancestors().enumerate().find_map(|(up, above)| {
        let rest = file.strip_prefix(above).ok()?;
        Some(std::iter::repeat_n(Path::new(".."), up).collect::<PathBuf>().join(rest))
    })
}

type PackageDocument = (PathBuf, serde_json::Result<Arc<PackageSource>>);

fn with_library<'a>(
    preloaded: &ManifestCache,
    root: Option<&'a Path>,
    package: Option<&'a PackageDocument>,
) -> (Option<Library<'a>>, ManifestCache) {
    let mut manifests = Arc::clone(preloaded);
    let (Some(root), Some((_, Ok(source)))) = (root, package) else { return (None, manifests) };
    let path = root.join("package.json");
    if !preloaded.contains_key(&path) {
        Arc::make_mut(&mut manifests).entry(path).or_insert_with(|| Arc::clone(source));
    }
    (Some(Library { root, package_json: &source.manifest }), manifests)
}

/// The package.json of the library `manifest` belongs to: the one next to it,
/// or its nearest ancestor for a declaration entry. A nested CEM must be
/// named by the ancestor's `customElements` field.
fn owning_package_json(
    manifest: &Path,
    manifests: &ManifestCache,
) -> Result<Option<PackageDocument>, Error> {
    let tag_map = manifest.to_str().is_some_and(declarations::is_declaration_path);
    let next_to = manifest.with_file_name("package.json");
    if let Some(value) = package_source(&next_to, manifests)? {
        return Ok(Some((next_to, value)));
    }
    let Ok(absolute) = crate::files::bounded::absolute(manifest) else { return Ok(None) };
    absolute
        .ancestors()
        .skip(2)
        .find_map(|dir| {
            let path = dir.join("package.json");
            let value = match package_source(&path, manifests).transpose()? {
                Ok(value) => value.ok()?,
                Err(error) => return Some(Err(error)),
            };
            let declared = value.manifest.custom_elements_target().map(|p| p.join_under(dir));
            let owns = tag_map || declared.as_ref() == Some(&absolute);
            owns.then_some(Ok((path, Ok(value))))
        })
        .transpose()
}

/// A preloaded package or an optional probe, preserving errors in an adjacent manifest.
fn package_source(
    path: &Path,
    manifests: &ManifestCache,
) -> Result<Option<serde_json::Result<Arc<PackageSource>>>, Error> {
    if let Some(source) = manifests.get(path) {
        return Ok(Some(Ok(Arc::clone(source))));
    }
    match text(path) {
        Ok(text) => Ok(Some(PackageSource::parse(text.into_bytes()))),
        Err(source) if source.kind() == io::ErrorKind::FileTooLarge => {
            Err(Error::Read { path: path.to_owned(), source })
        }
        Err(_) => Ok(None),
    }
}

/// The directory of the `.d.ts` entry point that package.json names, else
/// `dir`; also `dir` when the directory, with symlinks followed, is outside
/// `dir`.
fn types_dir(types: Option<&str>, dir: &Path) -> PathBuf {
    types
        .and_then(|types| {
            let types_dir = crate::files::bounded::canonicalize(dir.join(types).parent()?).ok()?;
            let manifest_dir = crate::files::bounded::canonicalize(dir_or_here(dir)).ok()?;
            types_dir.starts_with(manifest_dir).then_some(types_dir)
        })
        .unwrap_or_else(|| dir.to_path_buf())
}

/// Collects project source files under `root` using custom `scan` paths/globs when non-empty,
/// or the default project layout (`src/**/*.rs`, `templates/**/*`, `**/*.html`) when empty,
/// skipping `target/`, `.git/`, `node_modules/`, and `.unlazy/`.
#[cfg(feature = "build")]
pub(crate) fn project_sources(root: &Path, scan: &[String]) -> io::Result<Vec<SourceFile>> {
    let collected = match scan {
        [] => default_sources(root)?,
        patterns => patterns
            .iter()
            .try_fold(ScanFiles::new(), |files, pattern| scan_entry(root, pattern, files))?,
    };
    collected
        .into_iter()
        .map(|(path, kind)| {
            let text = text(&path).map_err(scan_error(&path))?;
            Ok(SourceFile { kind, text })
        })
        .collect()
}

#[cfg(feature = "build")]
#[derive(Debug, thiserror::Error)]
#[error("{}: {source}", path.display())]
struct ScanError {
    path: PathBuf,
    source: io::Error,
}

#[cfg(feature = "build")]
pub(crate) fn scan_error(path: &Path) -> impl Fn(io::Error) -> io::Error + Copy {
    move |source| io::Error::new(source.kind(), ScanError { path: path.to_owned(), source })
}

// Only scan roots are optional. A missing entry discovered during traversal is an incomplete scan.
#[cfg(feature = "build")]
pub(crate) fn scan_metadata(path: &Path) -> io::Result<Option<crate::files::bounded::Metadata>> {
    match crate::files::bounded::metadata(path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some).map_err(scan_error(path)),
    }
}

#[cfg(feature = "build")]
type ScanFiles = BTreeMap<PathBuf, SourceKind>;

#[cfg(feature = "build")]
fn default_sources(root: &Path) -> io::Result<ScanFiles> {
    let scope = ScanScope { root };
    collect_source_dir(root, scope, ScanLayout::Default, ScanFiles::new())
}

#[cfg(feature = "build")]
fn scan_entry(root: &Path, pattern: &str, files: ScanFiles) -> io::Result<ScanFiles> {
    let normalized = pattern.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Ok(files);
    }
    if !trimmed.contains(['*', '?']) {
        let target = match trimmed {
            "." => root.to_owned(),
            name => root.join(name),
        };
        let scope = ScanScope { root };
        return scan_target(target, scope, files);
    }
    // The literal prefix is already matched by construction of the traversal root.
    let mut segments = trimmed.split('/').filter(|s| !s.is_empty()).peekable();
    let prefix = std::iter::from_fn(|| segments.next_if(|seg| !seg.contains(['*', '?'])));
    let base_dir: PathBuf = std::iter::once(root).chain(prefix.map(Path::new)).collect();
    if scan_metadata(&base_dir)?.is_none() {
        return Ok(files);
    }
    let compiled: Vec<_> = segments
        .map(|segment| match segment {
            "**" => GlobSegment::Recursive,
            name => GlobSegment::Name(name.to_owned()),
        })
        .collect();
    let scope = ScanScope { root };
    collect_source_dir(
        &base_dir,
        scope,
        ScanLayout::Glob { pattern: &compiled, parent: &[] },
        files,
    )
}

#[cfg(feature = "build")]
enum GlobSegment {
    Recursive,
    Name(String),
}

#[cfg(feature = "build")]
#[derive(Clone, Copy)]
enum ScanLayout<'a> {
    Default,
    Explicit,
    Glob { pattern: &'a [GlobSegment], parent: &'a [&'a str] },
}

#[cfg(feature = "build")]
#[derive(Clone, Copy)]
struct ScanScope<'a> {
    root: &'a Path,
}

#[cfg(feature = "build")]
impl ScanScope<'_> {
    fn kind(self, path: &Path, layout: ScanLayout<'_>) -> Option<SourceKind> {
        match layout {
            ScanLayout::Default => source_kind(self.root, path),
            // Absolute targets outside the project can still have explicit source extensions.
            ScanLayout::Explicit | ScanLayout::Glob { .. } => path
                .strip_prefix(self.root)
                .ok()
                .or_else(|| path.file_name().map(Path::new))
                .and_then(scan_file_kind),
        }
    }
}

#[cfg(feature = "build")]
fn scan_target(target: PathBuf, scope: ScanScope<'_>, files: ScanFiles) -> io::Result<ScanFiles> {
    let Some(meta) = scan_metadata(&target)? else { return Ok(files) };
    if meta.is_dir() && !is_ignored_workspace_dir(&target) {
        return collect_source_dir(&target, scope, ScanLayout::Explicit, files);
    }
    if meta.is_file()
        && let Some(kind) = scope.kind(&target, ScanLayout::Explicit)
    {
        return Ok(add_source(target, kind, files));
    }
    Ok(files)
}

#[cfg(feature = "build")]
fn collect_source_dir(
    dir: &Path,
    scope: ScanScope<'_>,
    layout: ScanLayout<'_>,
    files: ScanFiles,
) -> io::Result<ScanFiles> {
    let at_dir = scan_error(dir);
    crate::files::bounded::read_dir(dir).map_err(at_dir)?.try_fold(files, |files, entry| {
        visit_source_entry(&entry.map_err(at_dir)?, scope, layout, files)
    })
}

#[cfg(feature = "build")]
enum ScanEntry {
    Directory,
    Source(SourceKind),
}

#[cfg(feature = "build")]
fn visit_source_entry(
    entry: &crate::files::bounded::DirEntry,
    scope: ScanScope<'_>,
    layout: ScanLayout<'_>,
    files: ScanFiles,
) -> io::Result<ScanFiles> {
    let path = entry.path();
    let file_type = crate::files::bounded::file_type(entry).map_err(scan_error(&path))?;
    let item = match (file_type.is_dir(), file_type.is_file()) {
        (true, _) if !is_ignored_workspace_dir(&path) => Some(ScanEntry::Directory),
        (_, true) => scope.kind(&path, layout).map(ScanEntry::Source),
        _ => None,
    };
    let Some(item) = item else { return Ok(files) };
    let collect = |next, current| match item {
        ScanEntry::Directory => collect_source_dir(&path, scope, next, current),
        ScanEntry::Source(kind) => Ok(add_source(path, kind, current)),
    };
    let ScanLayout::Glob { pattern, parent } = layout else { return collect(layout, files) };
    let file_name = entry.file_name();
    let name = file_name.to_str().ok_or_else(|| {
        scan_error(&entry.path())(io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 scan path"))
    })?;
    let segments: Vec<_> = parent.iter().copied().chain([name]).collect();
    match (match_glob_segments(pattern, &segments), &item) {
        // A glob selecting a directory selects its whole subtree.
        (GlobMatch::Full, _) => collect(ScanLayout::Explicit, files),
        (GlobMatch::Prefix, ScanEntry::Directory) => {
            collect(ScanLayout::Glob { pattern, parent: &segments }, files)
        }
        (GlobMatch::Miss, _) | (GlobMatch::Prefix, ScanEntry::Source(_)) => Ok(files),
    }
}

#[cfg(feature = "build")]
fn add_source(path: PathBuf, kind: SourceKind, mut files: ScanFiles) -> ScanFiles {
    files.entry(path).or_insert(kind);
    files
}

#[cfg(feature = "build")]
enum GlobMatch {
    Full,
    Prefix,
    Miss,
}

#[cfg(feature = "build")]
fn match_glob_segments(mut pat: &[GlobSegment], mut path: &[&str]) -> GlobMatch {
    let mut retry = None;
    while let [name, tail @ ..] = path {
        (pat, path, retry) = match (pat, retry) {
            // Only the latest ** needs to grow: it can absorb any earlier shift.
            ([GlobSegment::Recursive, rest @ ..], _) => (rest, path, Some((pat, tail))),
            ([GlobSegment::Name(p), rest @ ..], _) if matches_glob(p, name) => (rest, tail, retry),
            (_, Some((star, next))) => (star, next, None),
            (_, None) => return GlobMatch::Miss,
        };
    }
    if pat.iter().all(|segment| matches!(segment, GlobSegment::Recursive)) {
        GlobMatch::Full
    } else {
        GlobMatch::Prefix
    }
}

#[cfg(feature = "build")]
pub(crate) fn scan_file_kind(path: &Path) -> Option<SourceKind> {
    match path.extension().and_then(std::ffi::OsStr::to_str) {
        Some("rs") => Some(SourceKind::Rust),
        Some(
            "html" | "htm" | "jinja" | "jinja2" | "j2" | "tera" | "tmpl" | "tpl" | "hbs"
            | "handlebars" | "mustache" | "liquid" | "twig",
        ) => Some(SourceKind::Html),
        Some("txt" | "md" | "xml")
            if path.components().any(|part| part.as_os_str() == "templates") =>
        {
            Some(SourceKind::Html)
        }
        _ => None,
    }
}

#[cfg(feature = "build")]
fn source_kind(root: &Path, path: &Path) -> Option<SourceKind> {
    let rel = path.strip_prefix(root).ok()?;
    if rel.starts_with("templates") {
        return scan_file_kind(rel);
    }
    match rel.extension()?.to_str()? {
        "html" => Some(SourceKind::Html),
        "rs" if rel.starts_with("src") => Some(SourceKind::Rust),
        _ => None,
    }
}

#[cfg(feature = "build")]
pub(crate) fn is_ignored_workspace_dir(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "target" | ".git" | "node_modules" | ".unlazy"))
}

#[cfg(test)]
#[cfg(feature = "build")]
mod tests {
    use std::{io, path::PathBuf};

    use oxc_allocator::Allocator;
    use sofi_test_common::fixture;
    use sofi_types::{
        codegen::{Error, Input},
        integrity::Integrity,
        package_name::PackageId,
        pin::{Pin, Pins},
    };

    use crate::{
        files::read::{InputPaths, inputs, portable_source},
        packages::{
            Cache,
            exports::{ManifestCache, PackageSource, Packages},
            locked_pins,
        },
        test_support::integrity,
    };

    /// A library in a temporary directory whose sofi.lock pins lit 3.3.1 by the
    /// integrity of its tarball `lit 3.3.1`, and a cache that holds a package
    /// under the integrity `cached_integrity`.
    fn library(cached_integrity: &Integrity) -> io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        let pinned_integrity = integrity(b"lit 3.3.1");
        fixture::write(
            tmp.path().join("sofi.lock"),
            format!(
                "version = 1\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{pinned_integrity}\" }}\n"
            ),
        )?;
        let package_json = r#"{ "main": "index.js" }"#;
        let dir = Cache::new(tmp.path().join("cache")).package(cached_integrity);
        dir.store(|into| fixture::write(into.join("package.json"), package_json))?;
        Ok(tmp)
    }

    #[rstest::rstest]
    #[case::manifest("custom-elements.json")]
    #[case::adjacent("package.json")]
    #[case::declaration("x.d.ts")]
    #[case::css("tokens.css")]
    fn oversized_text_reports_path_before_parsing(#[case] input: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::files::bounded::canonicalize(tmp.path()).unwrap();
        let manifest = root.join("custom-elements.json");
        let css = root.join("tokens.css");
        fixture::write(
            &manifest,
            r#"{"schemaVersion":"1.0.0","modules":[{"kind":"javascript-module","path":"x.js"}]}"#,
        )
        .unwrap();
        fixture::write(&css, "").unwrap();
        let oversized = root.join(input);
        fixture::sparse(&oversized, 64 * 1024 * 1024 + 1).unwrap();
        let allocator = Allocator::default();
        let packages = Packages { cache: None, pins: None, manifests: &ManifestCache::default() };
        let result = inputs(
            (&allocator, &manifest),
            (None, &[css]),
            packages,
            crate::model::from_manifest::Projection::Bindings,
        );
        assert!(matches!(result, Err(Error::Read { path, source })
            if path == oversized && source.kind() == io::ErrorKind::FileTooLarge));
    }

    #[test]
    fn a_file_is_shown_relative_to_the_manifest_directory_as_given() {
        let tmp = tempfile::tempdir().unwrap();
        crate::files::bounded::create_dir_all(tmp.path().join("lib/dist")).unwrap();
        fixture::write(tmp.path().join("lib/dist/x.d.ts"), "").unwrap();
        fixture::write(tmp.path().join("sofi.lock"), "").unwrap();
        let real = |path: &str| crate::files::bounded::canonicalize(tmp.path().join(path)).unwrap();
        let paths = InputPaths {
            manifest_dir: PathBuf::from("lib"),
            canonical_manifest_dir: Some(real("lib")),
            packages: vec![],
        };
        let project = |path: &str| Input::Project { path: path.into() };
        assert_eq!(paths.input(real("lib/dist/x.d.ts")), project("lib/dist/x.d.ts"));
        assert_eq!(paths.input(real("sofi.lock")), project("lib/../sofi.lock"));
    }

    #[test]
    fn a_cached_file_is_named_by_the_package_that_pins_its_directory() {
        let tmp = library(&integrity(b"lit 3.3.1")).unwrap();
        let cache = Cache::new(tmp.path().join("cache"));
        let pins = locked_pins(tmp.path()).unwrap().map(|(_, pins)| pins);
        let paths = InputPaths::new(tmp.path(), Some(&cache), pins.as_ref());
        let file = cache.package(&integrity(b"lit 3.3.1")).path().join("package.json");
        let lit = Input::Cached {
            id: PackageId { name: "lit".parse().unwrap(), version: "3.3.1".parse().unwrap() },
        };
        assert_eq!(paths.input(file), lit);
        assert!(matches!(paths.input(tmp.path().join("sofi.lock")), Input::Project { .. }));
    }

    /// What reading a library whose `x.d.ts` is `declarations` says it looked
    /// for in vain, with lit 3.3.1 pinned and missing from the cache.
    fn absent(declarations: &str) -> (tempfile::TempDir, Vec<Input>) {
        let tmp = tempfile::tempdir().unwrap();
        fixture::write(tmp.path().join("package.json"), "{}").unwrap();
        fixture::write(tmp.path().join("x.d.ts"), declarations).unwrap();
        let manifest = tmp.path().join("custom-elements.json");
        let modules =
            r#"{"schemaVersion":"1.0.0","modules":[{"kind":"javascript-module","path":"x.js"}]}"#;
        fixture::write(&manifest, modules).unwrap();
        let pin = Pin { version: "3.3.1".parse().unwrap(), integrity: integrity(b"lit 3.3.1") };
        let pins = Pins::from_iter([("lit".parse().unwrap(), pin)]);
        let cache = Cache::new(tmp.path().join("cache"));
        let packages = Packages {
            cache: Some(&cache),
            pins: Some(&pins),
            manifests: &ManifestCache::default(),
        };
        let allocator = Allocator::default();
        let inputs = inputs(
            (&allocator, &manifest),
            (None, &[]),
            packages,
            crate::model::from_manifest::Projection::Bindings,
        )
        .unwrap();
        let absent = inputs
            .tracked
            .into_iter()
            .filter(|input| matches!(input, Input::Absent { .. }))
            .collect();
        (tmp, absent)
    }

    #[test]
    fn a_locked_package_the_cache_lacks_is_watched_at_its_directory() {
        let (tmp, absent) = absent("import { A } from 'lit'; export type T = A;");
        let dir = Cache::new(tmp.path().join("cache")).package(&integrity(b"lit 3.3.1"));
        assert_eq!(absent, [Input::Absent { path: dir.path().to_path_buf() }]);
    }

    #[test]
    fn a_relative_import_that_leads_nowhere_is_watched_at_its_declaration_file() {
        let (tmp, absent) = absent("import { A } from './y'; export type T = A;");
        assert_eq!(absent, [Input::Absent { path: tmp.path().join("y.d.ts") }]);
    }

    #[test]
    fn cached_manifest_uses_portable_package_source_label() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path().join("cache"));
        let dir = cache.package(&integrity(b"shoelace")).path().to_path_buf();
        crate::files::bounded::create_dir_all(dir.join("dist")).unwrap();
        let manifest = dir.join("dist/custom-elements.json");
        fixture::write(&manifest, r#"{"schemaVersion":"1.0.0","modules":[]}"#).unwrap();
        let pkg = PackageSource::parse(
            br#"{"name": "@shoelace-style/shoelace", "version": "2.20.1"}"#.to_vec(),
        )
        .unwrap();
        let label =
            portable_source(&manifest, Some(&cache), Some(&(dir.join("package.json"), Ok(pkg))));
        assert_eq!(label, "@shoelace-style/shoelace@2.20.1/dist/custom-elements.json");
    }
}

#[cfg(test)]
#[cfg(feature = "build")]
mod scan_tests {
    use sofi_test_common::fixture;

    use crate::{
        files::read::project_sources,
        used::{
            SourceFile,
            SourceKind::{Html, Rust},
            UsedMentions,
        },
    };

    #[rstest::rstest]
    #[case::zero_segments("src/**/lib.rs", "src/lib.rs", true)]
    #[case::adjacent_globstars("**/**/lib.rs", "a/b/lib.rs", true)]
    #[case::trailing_globstars("*.rs/**/**", "lib.rs", true)]
    #[case::retry_partial_match("**/a/b.rs", "a/a/b.rs", true)]
    #[case::multiple_globstars("**/a/**/b.rs", "x/a/y/z/b.rs", true)]
    #[case::matched_directory("src/p*", "src/pages/nested/page.rs", true)]
    #[case::single_segment("*/lib.rs", "a/b/lib.rs", false)]
    #[case::embedded_stars("a**/lib.rs", "a/b/lib.rs", false)]
    #[case::single_unicode_character("**/x?.rs", "a/x界.rs", true)]
    #[case::not_two_characters("**/x?.rs", "a/x12.rs", false)]
    #[case::long_near_miss(
        &format!("{}missing.rs", "**/a/".repeat(32)),
        &format!("{}lib.rs", "a/".repeat(64)),
        false
    )]
    fn scan_glob(#[case] pattern: &str, #[case] file: &str, #[case] matched: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(file);
        crate::files::bounded::create_dir_all(path.parent().unwrap()).unwrap();
        fixture::write(path, "").unwrap();
        let files = project_sources(tmp.path(), &[pattern.to_owned()]).unwrap();
        assert_eq!(!files.is_empty(), matched);
    }

    #[cfg(unix)]
    #[test]
    fn scan_glob_skips_unreadable_directories_that_cannot_match() {
        let tmp = tempfile::tempdir().unwrap();
        let ignored = tmp.path().join("src/other");
        fixture::create_dir(&ignored).unwrap();
        fixture::write(tmp.path().join("src/main.rs"), "XButton").unwrap();
        let dir = crate::files::bounded::open(&ignored).unwrap();
        fixture::chmod(&dir, 0o000).unwrap();
        let result = project_sources(tmp.path(), &["src/*.rs".to_owned()]);
        fixture::chmod(&dir, 0o700).unwrap();
        assert_eq!(result.unwrap(), [SourceFile { kind: Rust, text: "XButton".into() }]);
    }

    #[test]
    fn scan_explicit_template_glob_outside_templates() {
        let tmp = tempfile::tempdir().unwrap();
        let views = tmp.path().join("views/partials");
        crate::files::bounded::create_dir_all(&views).unwrap();
        fixture::write(views.join("card.hbs"), "<sl-card>").unwrap();
        let files = project_sources(tmp.path(), &["views/**/*.hbs".into()]).unwrap();
        assert_eq!(files, [SourceFile { kind: Html, text: "<sl-card>".into() }]);
    }

    #[rstest::rstest]
    #[case::file("README.md")]
    #[case::directory(".")]
    #[case::glob("**/*.md")]
    fn scan_ignores_templates_above_project_root(#[case] pattern: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("templates/app");
        crate::files::bounded::create_dir_all(&root).unwrap();
        fixture::write(root.join("README.md"), "<sl-example>").unwrap();
        let files = project_sources(&root, &[pattern.into()]).unwrap();
        assert_eq!(files, []);
    }

    #[rstest::rstest]
    #[case::default_layout(&[])]
    #[case::directory(&["templates"])]
    #[case::glob(&["templates/**/*"])]
    fn scan_templates_excludes_assets(#[case] patterns: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("templates/partials");
        crate::files::bounded::create_dir_all(&dir).unwrap();
        fixture::write(dir.join("logo.png"), [0xff, 0xfe]).unwrap();
        fixture::write(dir.join("font.woff2"), "<sl-asset></sl-asset>").unwrap();
        fixture::write(dir.join("card.j2"), "<sl-card></sl-card>").unwrap();
        fixture::write(dir.join("notice.txt"), "<sl-notice></sl-notice>").unwrap();
        let scan: Vec<_> = patterns.iter().map(|pattern| (*pattern).to_owned()).collect();
        let mentions = UsedMentions::scan_project_paths(tmp.path(), &scan);
        assert_eq!(
            mentions.tags(),
            &std::collections::BTreeSet::from(["sl-card".to_owned(), "sl-notice".to_owned()])
        );
    }

    #[test]
    fn default_layout_keeps_template_rust_and_sorts_overlapping_scans() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        crate::files::bounded::create_dir_all(root.join("templates")).unwrap();
        crate::files::bounded::create_dir_all(root.join("src")).unwrap();
        fixture::write(root.join("templates/z.rs"), "last").unwrap();
        fixture::write(root.join("templates/a.txt"), "middle").unwrap();
        fixture::write(root.join("src/b.rs"), "first").unwrap();
        fixture::write(root.join("src/a.txt"), "ignored").unwrap();
        fixture::write(root.join("outside.rs"), "ignored").unwrap();
        let defaults = project_sources(root, &[]).unwrap();
        assert_eq!(
            defaults.iter().map(|f| (f.kind, f.text.as_str())).collect::<Vec<_>>(),
            [(Rust, "first"), (Html, "middle"), (Rust, "last")]
        );
        let patterns = ["templates/**", "src/*.rs", "templates/z.rs"].map(String::from);
        assert_eq!(project_sources(root, &patterns).unwrap(), defaults);
    }

    #[test]
    fn scan_templates_excludes_explicit_binary_before_reading() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("templates");
        fixture::create_dir(&dir).unwrap();
        let logo = dir.join("logo.png");
        fixture::write(&logo, [0xff, 0xfe]).unwrap();
        assert_eq!(project_sources(tmp.path(), &["templates/logo.png".into()]).unwrap(), []);
    }

    #[rstest::rstest]
    #[case::default_layout(&[])]
    #[case::file(&["src/page.rs"])]
    #[case::directory(&["src"])]
    #[case::glob(&["src/**/*.rs"])]
    fn invalid_source_reports_path_and_disables_pruning(#[case] patterns: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fixture::create_dir(root.join("src")).unwrap();
        let path = root.join("src/page.rs");
        fixture::write(&path, [0xff]).unwrap();
        let scan: Vec<_> = patterns.iter().copied().map(String::from).collect();
        let err = project_sources(root, &scan).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(UsedMentions::scan_project_paths(root, &scan).matches("x-card", "XCard", "Card"));
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::metadata("blocked/page.rs", "blocked/page.rs")]
    #[case::glob_base("blocked/*.rs", "blocked")]
    fn blocked_scan_paths_are_not_empty_matches(#[case] pattern: &str, #[case] failed: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fixture::write(root.join("blocked"), "").unwrap();
        let scan = [pattern.to_owned()];
        let err = project_sources(root, &scan).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotADirectory);
        assert!(err.to_string().contains(&root.join(failed).display().to_string()));
        assert!(UsedMentions::scan_project_paths(root, &scan).matches("x-card", "XCard", "Card"));
    }

    #[test]
    fn missing_scan_targets_and_unmatched_globs_still_allow_pruning() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fixture::write(root.join("app.rs"), "XButton").unwrap();
        let scan = ["app.rs", "extra.rs", "missing/*.rs", "**/unmatched.rs"].map(String::from);
        let mentions = UsedMentions::scan_project_paths(root, &scan);
        assert!(mentions.matches("x-button", "XButton", "Button"));
        assert!(!mentions.matches("x-card", "XCard", "Card"));
    }

    #[test]
    fn oversized_text_scan_reports_path_and_disables_pruning() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("page.html");
        fixture::sparse(&path, 64 * 1024 * 1024 + 1).unwrap();
        let err = project_sources(tmp.path(), &["*.html".into()]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::FileTooLarge);
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(UsedMentions::scan_project(tmp.path()).matches("x-tag", "XTag", "Tag"));
    }

    #[test]
    fn scan_project_paths_reads_custom_directories_and_globs_and_keeps_default_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        crate::files::bounded::create_dir_all(root.join("src")).unwrap();
        crate::files::bounded::create_dir_all(root.join("crates/pages/src")).unwrap();
        crate::files::bounded::create_dir_all(root.join("crates/pages/views")).unwrap();
        crate::files::bounded::create_dir_all(root.join("crates/other/src")).unwrap();

        fixture::write(root.join("src/main.rs"), "let _ = \"sl-default\";\n").unwrap();
        fixture::write(root.join("crates/pages/src/lib.rs"), "use ui::SlPage;\n").unwrap();
        fixture::write(root.join("crates/pages/views/card.jinja"), "<sl-template></sl-template>\n")
            .unwrap();
        fixture::write(root.join("crates/other/src/lib.rs"), "use ui::SlIgnoredCrate;\n").unwrap();

        let default = UsedMentions::scan_project(root);
        assert!(default.tags().contains("sl-default"));
        assert!(!default.idents().contains("SlPage"));
        assert!(!default.tags().contains("sl-template"));

        let custom = UsedMentions::scan_project_paths(
            root,
            &["src".to_owned(), "crates/pages/views".to_owned(), "crates/p*/src".to_owned()],
        );
        assert!(custom.tags().contains("sl-default"));
        assert!(custom.idents().contains("SlPage"));
        assert!(custom.tags().contains("sl-template"));
        assert!(!custom.idents().contains("SlIgnoredCrate"));
    }
}
