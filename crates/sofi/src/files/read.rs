//! Reading the inputs of a run: the manifest, the package.json next to it,
//! the pins and the declaration files its types come from.
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use sofi_types::{
    codegen::{Diagnostic, Error, Input},
    import_base::ImportBase,
    pin::Pins,
};
#[cfg(feature = "packages")]
use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::Pin,
};

#[cfg(feature = "tooling")]
use crate::glob::matches_glob;
#[cfg(feature = "packages")]
use crate::plan::import_map::CachedPackage;
#[cfg(feature = "tooling")]
use crate::used::{SourceFile, SourceKind};
#[cfg(feature = "packages")]
use crate::{
    build_host::env_path,
    packages::{Cache, sofi_toml_pins},
};
use crate::{
    manifest::{
        cem::Manifest,
        declarations::{self, LoadedDeclarations},
    },
    packages::exports::{self, DeclarationSources, Library, Packages, dir_or_here},
    plan::import_map::DependencyImports,
};

pub(crate) fn text(path: &Path) -> io::Result<String> {
    oxc_resolver::FileSystemOs::validate_string(crate::files::bounded::read_text_bytes(path)?)
}

/// What [`Elements::generate`](crate::Elements::generate) reads.
pub(crate) struct Inputs<'a> {
    /// Portable label for the manifest in generated file headers.
    pub(crate) source: String,
    /// The manifest parsed once, or why it is malformed, which generation
    /// reports.
    pub(crate) manifest: Result<LoadedManifest<'a>, Error>,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PackageJson>,
    /// CSS source files read for `pub mod tokens`.
    pub(crate) tokens_css: Vec<String>,
    /// Inputs to track besides the manifest and its package.json, including absent paths.
    pub(crate) tracked: Vec<Input>,
}

/// A manifest that parsed, with what depends on it.
pub(crate) struct LoadedManifest<'a> {
    pub(crate) manifest: Manifest,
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
    pub(crate) value: Result<serde_json::Value, serde_json::Error>,
    /// The import map of the library's dependencies.
    pub(crate) imports: DependencyImports,
}

#[cfg(test)]
pub(crate) fn fixture(json: &str) -> Result<Inputs<'static>, Error> {
    let graph = declarations::Declarations::new(
        PathBuf::new(),
        std::collections::BTreeMap::new(),
        None,
        None,
    );
    let source = String::from("custom-elements.json");
    let manifest = serde_json::from_str(json)
        .map_err(|error| Error::Json { path: PathBuf::from(&source), source: error })?;
    Ok(Inputs {
        source,
        manifest: Ok(LoadedManifest {
            manifest,
            declarations: LoadedDeclarations { graph, modules: std::collections::BTreeMap::new() },
            cache_diagnostics: Vec::new(),
        }),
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
    import_base: Option<&ImportBase>,
    packages: Packages<'_>,
) -> Result<Inputs<'a>, Error> {
    #[cfg(feature = "packages")]
    let cache = packages.cache.cloned().or_else(Cache::user);
    let manifest_text =
        text(manifest).map_err(|source| Error::Read { path: manifest.to_path_buf(), source })?;
    let manifest_dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    // A leading `..` of a relative path is not a place on its own, so the paths
    // that reach it are absolute.
    let absolute = |path: &Path| {
        crate::files::bounded::absolute(dir_or_here(path))
            .map_err(|source| Error::Read { path: path.to_path_buf(), source })
    };
    let absolute_manifest_dir = absolute(&manifest_dir)?;
    // One package.json and one set of pins serve both the import map and the types.
    let library_package_json = owning_package_json(manifest)?;
    let source_label = portable_source(
        manifest,
        #[cfg(feature = "packages")]
        cache.as_ref(),
        library_package_json.as_ref(),
    );
    // The types sit relative to a package.json next to the manifest only.
    let adjacent = library_package_json
        .as_ref()
        .filter(|(path, _)| *path == manifest.with_file_name("package.json"))
        .and_then(|(_, value)| value.as_ref().ok());
    let types_dir =
        types.map(absolute).unwrap_or_else(|| Ok(types_dir(adjacent, &absolute_manifest_dir)))?;
    // The pins are the ones given, else the `[pins]` of the sofi.toml of the
    // package a build script runs for, as cargo reads the Cargo.lock there;
    // outside a build script there is no such package.
    #[cfg(feature = "packages")]
    let config = match packages.pins {
        Some(_) => None,
        None => {
            env_path("CARGO_MANIFEST_DIR").map(|root| sofi_toml_pins(&root)).transpose()?.flatten()
        }
    };
    #[cfg(not(feature = "packages"))]
    let config: Option<(PathBuf, Pins)> = None;
    let pins = packages.pins.or_else(|| config.as_ref().map(|(_, pins)| pins));
    #[cfg(feature = "packages")]
    let paths = InputPaths::new(&manifest_dir, cache.as_ref(), pins);
    #[cfg(not(feature = "packages"))]
    let paths = InputPaths::new(&manifest_dir);
    let library_root =
        library_package_json.as_ref().and_then(|(path, _)| absolute(path.parent()?).ok());
    let library = library_package_json
        .as_ref()
        .zip(library_root.as_deref())
        .and_then(|((_, value), root)| Some(Library { root, package_json: value.as_ref().ok()? }));
    let scope = DeclarationSources {
        library,
        pins,
        #[cfg(feature = "packages")]
        cache: cache.as_ref(),
    };
    let manifest_inputs = match serde_json::from_str::<Manifest>(&manifest_text) {
        Ok(cem) => {
            let (declarations, cache_diagnostics) = exports::declarations(
                allocator,
                exports::PackageRoots { types: &types_dir, manifest: &absolute_manifest_dir },
                declarations::entries(&types_dir, &cem),
                &scope,
            )?;
            Ok(LoadedManifest { manifest: cem, declarations, cache_diagnostics })
        }
        Err(source) => Err(Error::Json { path: manifest.to_path_buf(), source }),
    };
    let package_json = library_package_json
        .map(|(path, value)| {
            #[cfg(feature = "packages")]
            let imports = read_imports(import_base, pins, cache.as_ref())?;
            #[cfg(not(feature = "packages"))]
            let imports = read_imports(import_base, pins)?;
            Ok::<_, Error>(PackageJson { path: paths.project_path(&path), value, imports })
        })
        .transpose()?;
    let absent = absent_inputs(manifest, manifest_inputs.as_ref().ok(), config.as_ref());
    let tokens_css = tokens
        .iter()
        .map(|path| text(path).map_err(|source| Error::Read { path: path.clone(), source }))
        .collect::<Result<Vec<_>, _>>()?;
    let tracked = manifest_inputs
        .iter()
        .flat_map(|inputs| inputs.declarations.graph.read_files())
        .chain(config.iter().map(|(path, _)| path.clone()))
        .chain(package_json.iter().flat_map(|package| package.imports.read_files.iter().cloned()))
        .map(|file| paths.input(&file))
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

fn absent_inputs<'a>(
    manifest: &Path,
    manifest_inputs: Option<&'a LoadedManifest<'_>>,
    config: Option<&'a (PathBuf, Pins)>,
) -> impl Iterator<Item = Input> + 'a {
    let adjacent_path = manifest.with_file_name("package.json");
    manifest_inputs
        .into_iter()
        .flat_map(|inputs| inputs.declarations.graph.absent_files().cloned())
        .chain(crate::files::bounded::metadata(&adjacent_path).is_err().then_some(adjacent_path))
        .chain(
            config
                .into_iter()
                .filter(|(path, _)| path.ends_with("Cargo.toml"))
                .map(|(path, _)| path.with_file_name("sofi.toml")),
        )
        .map(|path| Input::Absent { path })
}

/// Replaces a machine-specific cache path with a portable `<pkg>@<ver>/<rel>` label.
fn portable_source(
    manifest: &Path,
    #[cfg(feature = "packages")] cache: Option<&Cache>,
    package_json: Option<&PackageDocument>,
) -> String {
    let Some(rel) = cached_manifest_path(
        manifest,
        #[cfg(feature = "packages")]
        cache,
    ) else {
        return manifest.display().to_string();
    };
    let pkg = package_json.and_then(|(_, res)| res.as_ref().ok());
    let name = pkg.and_then(|v| v.get("name")?.as_str()).filter(|s| !s.is_empty());
    let version = pkg.and_then(|v| v.get("version")?.as_str()).filter(|s| !s.is_empty());
    let label = match (name, version) {
        (Some(name), Some(version)) => Some(format!("{name}@{version}")),
        (Some(name), None) => Some(name.to_owned()),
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
    #[cfg(feature = "packages")] cache: Option<&Cache>,
) -> Option<String> {
    if manifest.is_relative() {
        return None;
    }
    #[cfg(feature = "packages")]
    {
        cache
            .and_then(|cache| npm_cache_path(manifest, &cache.npm()))
            .or_else(|| npm_layout_path(manifest))
    }
    #[cfg(not(feature = "packages"))]
    {
        npm_layout_path(manifest)
    }
}

#[cfg(feature = "packages")]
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
    #[cfg(feature = "packages")]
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

    #[cfg(not(feature = "packages"))]
    fn new(manifest_dir: &Path) -> Self {
        Self {
            manifest_dir: manifest_dir.to_path_buf(),
            canonical_manifest_dir: crate::files::bounded::canonicalize(dir_or_here(manifest_dir))
                .ok(),
            packages: Vec::new(),
        }
    }

    /// `file` as a run reports it.
    fn input(&self, file: &Path) -> Input {
        crate::files::bounded::canonicalize(file)
            .ok()
            .and_then(|real| self.packages.iter().find(|(dir, _)| real.starts_with(dir)))
            .map(|(_, input)| input.clone())
            .unwrap_or_else(|| Input::Project { path: self.project_path(file) })
    }

    /// `file` relative to the manifest's directory as given; as it is when
    /// that directory was given absolute.
    fn project_path(&self, file: &Path) -> PathBuf {
        self.canonical_manifest_dir
            .as_deref()
            .filter(|_| self.manifest_dir.is_relative())
            .zip(crate::files::bounded::canonicalize(file).ok())
            .and_then(|(dir, real)| relative(dir, &real))
            .map(|path| self.manifest_dir.join(path))
            .unwrap_or_else(|| file.to_path_buf())
    }
}

/// The canonical directory the `cache` holds `pin` in, with the package, when
/// it is there.
#[cfg(feature = "packages")]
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

type PackageDocument = (PathBuf, serde_json::Result<serde_json::Value>);

/// The package.json of the library `manifest` belongs to: the one next to it,
/// or the nearest above whose `customElements` names the manifest.
fn owning_package_json(manifest: &Path) -> Result<Option<PackageDocument>, Error> {
    let next_to = manifest.with_file_name("package.json");
    match text(&next_to) {
        Ok(text) => return Ok(Some((next_to, serde_json::from_str(&text)))),
        Err(source) if source.kind() == io::ErrorKind::FileTooLarge => {
            return Err(Error::Read { path: next_to, source });
        }
        Err(_) => {}
    }
    let Ok(absolute) = crate::files::bounded::absolute(manifest) else { return Ok(None) };
    absolute
        .ancestors()
        .skip(2)
        .find_map(|dir| {
            let path = dir.join("package.json");
            let value = match read_json(&path).transpose()? {
                Ok(value) => value,
                Err(error) => return Some(Err(error)),
            };
            let declared = value.get("customElements")?.as_str()?;
            (dir.join(declared.trim_start_matches("./")) == absolute)
                .then_some(Ok((path, Ok(value))))
        })
        .transpose()
}

/// The import map entries of the packages `pins` names, with the package.json
/// files of the `cache` that hold the integrity the pins name.
#[cfg(feature = "packages")]
fn read_imports(
    import_base: Option<&ImportBase>,
    pins: Option<&Pins>,
    cache: Option<&Cache>,
) -> Result<DependencyImports, Error> {
    import_base
        .map(|base| imports_from_pins(pins, base, cache))
        .transpose()
        .map(Option::unwrap_or_default)
}

#[cfg(not(feature = "packages"))]
fn read_imports(
    import_base: Option<&ImportBase>,
    pins: Option<&Pins>,
) -> Result<DependencyImports, Error> {
    import_base.map(|base| imports_from_pins(pins, base)).transpose().map(Option::unwrap_or_default)
}

#[cfg(feature = "packages")]
fn imports_from_pins(
    pins: Option<&Pins>,
    base: &ImportBase,
    cache: Option<&Cache>,
) -> Result<DependencyImports, Error> {
    let read =
        |_: &PackageName, pin: &Pin| cache.map(|cache| cached(cache, pin)).unwrap_or(Ok(None));
    pins.map(|pins| DependencyImports::from_pins(pins, read, base.clone())).unwrap_or_else(|| {
        Ok(DependencyImports { base: base.clone(), ..DependencyImports::default() })
    })
}

#[cfg(not(feature = "packages"))]
fn imports_from_pins(pins: Option<&Pins>, base: &ImportBase) -> Result<DependencyImports, Error> {
    pins.map(|pins| DependencyImports::from_pins(pins, |_, _| Ok(None), base.clone()))
        .unwrap_or_else(|| {
            Ok(DependencyImports { base: base.clone(), ..DependencyImports::default() })
        })
}

/// The JSON document at `path`, when it reads and parses.
fn read_json(path: &Path) -> Result<Option<serde_json::Value>, Error> {
    match text(path) {
        Ok(text) => Ok(serde_json::from_str(&text).ok()),
        Err(source) if source.kind() == io::ErrorKind::FileTooLarge => {
            Err(Error::Read { path: path.to_owned(), source })
        }
        Err(_) => Ok(None),
    }
}

/// The package.json of `pin` in the `cache` and the files beside it, when the
/// cache holds the package under the integrity the pin names; its directory
/// that cannot be listed is an error.
#[cfg(feature = "packages")]
fn cached(cache: &Cache, pin: &Pin) -> Result<Option<CachedPackage>, Error> {
    let dir = cache.package(&pin.integrity);
    if !dir.exists() {
        return Ok(None);
    }
    let package_json = dir.path().join("package.json");
    read_json(&package_json)?
        .map(|json| {
            let files = exports::files_in(dir.path())?;
            Ok(CachedPackage { package_json, json, files })
        })
        .transpose()
}

/// The directory of the `.d.ts` entry point that package.json names, else
/// `dir`; also `dir` when the directory, with symlinks followed, is outside
/// `dir`.
fn types_dir(package_json: Option<&serde_json::Value>, dir: &Path) -> PathBuf {
    package_json
        .and_then(|value| {
            let types = ["types", "typings"].iter().find_map(|key| value.get(key)?.as_str())?;
            let types_dir = crate::files::bounded::canonicalize(dir.join(types).parent()?).ok()?;
            let manifest_dir = crate::files::bounded::canonicalize(dir_or_here(dir)).ok()?;
            types_dir.starts_with(manifest_dir).then_some(types_dir)
        })
        .unwrap_or_else(|| dir.to_path_buf())
}

/// Collects project source files under `root` using custom `scan` paths/globs when non-empty,
/// or the default project layout (`src/**/*.rs`, `templates/**/*`, `**/*.html`) when empty,
/// skipping `target/`, `.git/`, `node_modules/`, `.unlazy/`, and `skip_vendor_dir`.
#[cfg(feature = "tooling")]
pub(crate) fn project_sources(
    root: &Path,
    skip_vendor_dir: Option<&Path>,
    scan: &[String],
) -> io::Result<Vec<SourceFile>> {
    let vendor = skip_vendor_dir.map(|dir| vendor_dir(root, dir));
    let collected = match scan {
        [] => default_sources(root, vendor.as_ref())?,
        patterns => patterns.iter().try_fold(ScanFiles::new(), |files, pattern| {
            scan_entry(root, pattern, vendor.as_ref(), files)
        })?,
    };
    collected
        .into_iter()
        .map(|(path, kind)| {
            let text = text(&path).map_err(scan_error(&path))?;
            Ok(SourceFile { kind, text })
        })
        .collect()
}

#[cfg(feature = "tooling")]
#[derive(Debug, thiserror::Error)]
#[error("{}: {source}", path.display())]
struct ScanError {
    path: PathBuf,
    source: io::Error,
}

#[cfg(feature = "tooling")]
pub(crate) fn scan_error(path: &Path) -> impl Fn(io::Error) -> io::Error + Copy {
    move |source| io::Error::new(source.kind(), ScanError { path: path.to_owned(), source })
}

// Only scan roots are optional. A missing entry discovered during traversal is an incomplete scan.
#[cfg(feature = "tooling")]
pub(crate) fn scan_metadata(path: &Path) -> io::Result<Option<crate::files::bounded::Metadata>> {
    match crate::files::bounded::metadata(path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some).map_err(scan_error(path)),
    }
}

#[cfg(feature = "tooling")]
type ScanFiles = std::collections::BTreeMap<PathBuf, SourceKind>;

#[cfg(feature = "tooling")]
struct VendorDir {
    path: PathBuf,
    canonical: Option<PathBuf>,
}

#[cfg(feature = "tooling")]
fn vendor_dir(root: &Path, dir: &Path) -> VendorDir {
    // The CLI may already have joined a relative config directory.
    let path = if dir.starts_with(root) { dir.to_owned() } else { root.join(dir) };
    let canonical = crate::files::bounded::canonicalize(&path).ok();
    VendorDir { path, canonical }
}

// Only the explicit traversal root can cross symlinks: DirEntry::file_type
// does not follow them. Project the exclusion back into the walk's spelling.
#[cfg(feature = "tooling")]
fn vendor_under(base: &Path, vendor: Option<&VendorDir>) -> Option<PathBuf> {
    let vendor = vendor?;
    let real =
        vendor.canonical.as_ref().and_then(|_| crate::files::bounded::canonicalize(base).ok());
    let (skip, root) =
        vendor.canonical.as_deref().zip(real.as_deref()).unwrap_or((&vendor.path, base));
    if root.starts_with(skip) {
        return Some(base.to_owned());
    }
    skip.strip_prefix(root).ok().map(|relative| base.join(relative))
}

#[cfg(feature = "tooling")]
fn default_sources(root: &Path, vendor: Option<&VendorDir>) -> io::Result<ScanFiles> {
    let skip = vendor_under(root, vendor);
    if skip.as_deref() == Some(root) {
        return Ok(ScanFiles::new());
    }
    let scope = ScanScope { root, skip: skip.as_deref() };
    collect_source_dir(root, scope, ScanLayout::Default, ScanFiles::new())
}

#[cfg(feature = "tooling")]
fn scan_entry(
    root: &Path,
    pattern: &str,
    vendor: Option<&VendorDir>,
    files: ScanFiles,
) -> io::Result<ScanFiles> {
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
        let skip = vendor_under(&target, vendor);
        let scope = ScanScope { root, skip: skip.as_deref() };
        return scan_target(target, scope, files);
    }
    // The literal prefix is already matched by construction of the traversal root.
    let mut segments = trimmed.split('/').filter(|s| !s.is_empty()).peekable();
    let prefix = std::iter::from_fn(|| segments.next_if(|seg| !seg.contains(['*', '?'])));
    let base_dir: PathBuf = std::iter::once(root).chain(prefix.map(Path::new)).collect();
    let skip = vendor_under(&base_dir, vendor);
    if skip.as_deref() == Some(&base_dir) || scan_metadata(&base_dir)?.is_none() {
        return Ok(files);
    }
    let compiled: Vec<_> = segments
        .map(|segment| match segment {
            "**" => GlobSegment::Recursive,
            name => GlobSegment::Name(name.to_owned()),
        })
        .collect();
    let scope = ScanScope { root, skip: skip.as_deref() };
    collect_source_dir(
        &base_dir,
        scope,
        ScanLayout::Glob { pattern: &compiled, parent: &[] },
        files,
    )
}

#[cfg(feature = "tooling")]
enum GlobSegment {
    Recursive,
    Name(String),
}

#[cfg(feature = "tooling")]
#[derive(Clone, Copy)]
enum ScanLayout<'a> {
    Default,
    Explicit,
    Glob { pattern: &'a [GlobSegment], parent: &'a [&'a str] },
}

#[cfg(feature = "tooling")]
#[derive(Clone, Copy)]
struct ScanScope<'a> {
    root: &'a Path,
    skip: Option<&'a Path>,
}

#[cfg(feature = "tooling")]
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

#[cfg(feature = "tooling")]
fn scan_target(target: PathBuf, scope: ScanScope<'_>, files: ScanFiles) -> io::Result<ScanFiles> {
    if scope.skip == Some(&target) {
        return Ok(files);
    }
    let Some(meta) = scan_metadata(&target)? else { return Ok(files) };
    if meta.is_dir() && !should_skip_source_dir(&target, scope.skip) {
        return collect_source_dir(&target, scope, ScanLayout::Explicit, files);
    }
    if meta.is_file()
        && let Some(kind) = scope.kind(&target, ScanLayout::Explicit)
    {
        return Ok(add_source(target, kind, files));
    }
    Ok(files)
}

#[cfg(feature = "tooling")]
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

#[cfg(feature = "tooling")]
enum ScanEntry {
    Directory,
    Source(SourceKind),
}

#[cfg(feature = "tooling")]
fn visit_source_entry(
    entry: &crate::files::bounded::DirEntry,
    scope: ScanScope<'_>,
    layout: ScanLayout<'_>,
    files: ScanFiles,
) -> io::Result<ScanFiles> {
    let path = entry.path();
    let file_type = crate::files::bounded::file_type(entry).map_err(scan_error(&path))?;
    let item = match (file_type.is_dir(), file_type.is_file()) {
        (true, _) if !should_skip_source_dir(&path, scope.skip) => Some(ScanEntry::Directory),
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
        (true, _) => collect(ScanLayout::Explicit, files),
        (false, ScanEntry::Directory) => {
            collect(ScanLayout::Glob { pattern, parent: &segments }, files)
        }
        (false, ScanEntry::Source(_)) => Ok(files),
    }
}

#[cfg(feature = "tooling")]
fn add_source(path: PathBuf, kind: SourceKind, mut files: ScanFiles) -> ScanFiles {
    files.entry(path).or_insert(kind);
    files
}

#[cfg(feature = "tooling")]
fn match_glob_segments(mut pat: &[GlobSegment], mut path: &[&str]) -> bool {
    let mut retry = None;
    while let [name, tail @ ..] = path {
        (pat, path, retry) = match (pat, retry) {
            // Only the latest ** needs to grow: it can absorb any earlier shift.
            ([GlobSegment::Recursive, rest @ ..], _) => (rest, path, Some((pat, tail))),
            ([GlobSegment::Name(p), rest @ ..], _) if matches_glob(p, name) => (rest, tail, retry),
            (_, Some((star, next))) => (star, next, None),
            (_, None) => return false,
        };
    }
    pat.iter().all(|segment| matches!(segment, GlobSegment::Recursive))
}

#[cfg(feature = "tooling")]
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

#[cfg(feature = "tooling")]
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

#[cfg(feature = "tooling")]
pub(crate) fn is_ignored_workspace_dir(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "target" | ".git" | "node_modules" | ".unlazy"))
}

#[cfg(feature = "tooling")]
fn should_skip_source_dir(dir: &Path, skip: Option<&Path>) -> bool {
    skip == Some(dir) || is_ignored_workspace_dir(dir)
}

#[cfg(test)]
#[cfg(feature = "packages")]
mod tests {
    use std::{
        io,
        path::{Path, PathBuf},
    };

    use oxc_allocator::Allocator;
    use sofi_test_common::fixture;
    use sofi_types::{
        codegen::{Error, Input},
        import_base::ImportBase,
        integrity::Integrity,
        package_name::PackageId,
        pin::{Pin, Pins},
    };

    use crate::{
        files::read::{InputPaths, imports_from_pins, inputs, portable_source},
        packages::{Cache, exports::Packages, sofi_toml_pins},
        plan::import_map::DependencyImports,
        test_support::integrity,
    };

    /// A library in a temporary directory whose sofi.toml pins lit 3.3.1 by the
    /// integrity of its tarball `lit 3.3.1`, and a cache that holds a package
    /// under the integrity `cached_integrity`.
    fn library(cached_integrity: &Integrity) -> io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        let pinned_integrity = integrity(b"lit 3.3.1");
        fixture::write(
            tmp.path().join("sofi.toml"),
            format!(
                "[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{pinned_integrity}\" }}\n"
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
        let packages = Packages { cache: None, pins: None };
        let result = inputs((&allocator, &manifest), (None, &[css]), None, packages);
        assert!(matches!(result, Err(Error::Read { path, source })
            if path == oversized && source.kind() == io::ErrorKind::FileTooLarge));
    }

    fn imports(dir: &Path) -> DependencyImports {
        let cache = Cache::new(dir.join("cache"));
        let pins = sofi_toml_pins(dir).unwrap().map(|(_, pins)| pins);
        imports_from_pins(pins.as_ref(), &ImportBase::default(), Some(&cache)).unwrap()
    }

    #[test]
    fn a_file_is_shown_relative_to_the_manifest_directory_as_given() {
        let tmp = tempfile::tempdir().unwrap();
        crate::files::bounded::create_dir_all(tmp.path().join("lib/dist")).unwrap();
        fixture::write(tmp.path().join("lib/dist/x.d.ts"), "").unwrap();
        fixture::write(tmp.path().join("sofi.toml"), "").unwrap();
        let real = |path: &str| crate::files::bounded::canonicalize(tmp.path().join(path)).unwrap();
        let paths = InputPaths {
            manifest_dir: PathBuf::from("lib"),
            canonical_manifest_dir: Some(real("lib")),
            packages: vec![],
        };
        assert_eq!(paths.project_path(&real("lib/dist/x.d.ts")), Path::new("lib/dist/x.d.ts"));
        assert_eq!(paths.project_path(&real("sofi.toml")), Path::new("lib/../sofi.toml"));
    }

    #[test]
    fn a_cached_file_is_named_by_the_package_that_pins_its_directory() {
        let tmp = library(&integrity(b"lit 3.3.1")).unwrap();
        let cache = Cache::new(tmp.path().join("cache"));
        let pins = sofi_toml_pins(tmp.path()).unwrap().map(|(_, pins)| pins);
        let paths = InputPaths::new(tmp.path(), Some(&cache), pins.as_ref());
        let file = cache.package(&integrity(b"lit 3.3.1")).path().join("package.json");
        let lit = Input::Cached {
            id: PackageId { name: "lit".parse().unwrap(), version: "3.3.1".parse().unwrap() },
        };
        assert_eq!(paths.input(&file), lit);
        assert!(matches!(paths.input(&tmp.path().join("sofi.toml")), Input::Project { .. }));
    }

    #[test]
    fn the_map_names_the_cached_package_json_it_read() {
        let tmp = library(&integrity(b"lit 3.3.1")).unwrap();
        let dir = Cache::new(tmp.path().join("cache")).package(&integrity(b"lit 3.3.1"));
        assert_eq!(imports(tmp.path()).read_files, [dir.path().join("package.json")]);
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
        let packages = Packages { cache: Some(&cache), pins: Some(&pins) };
        let allocator = Allocator::default();
        let inputs =
            inputs((&allocator, &manifest), (None, &[]), Some(&ImportBase::default()), packages)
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

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::algorithm(2)]
    #[case::digest(1)]
    #[case::manifest(0)]
    fn import_map_rejects_cache_links(#[case] level: usize) {
        let digest = integrity(b"lit 3.3.1");
        let tmp = library(&digest).unwrap();
        let package = Cache::new(tmp.path().join("cache")).package(&digest);
        assert_eq!(imports(tmp.path()).read_files, [package.path().join("package.json")]);
        let manifest = package.path().join("package.json");
        let link = manifest.ancestors().nth(level).unwrap();
        let target = tmp.path().join("other");
        crate::files::bounded::rename(link, &target).unwrap();
        fixture::symlink(target, link).unwrap();
        let imports = imports(tmp.path());
        assert_eq!(imports.read_files, Vec::<PathBuf>::new());
        let map = imports.with_library(&serde_json::json!({}), [].into_iter()).json();
        assert_eq!(map, r#"{"imports":{"lit/":"/vendor/lit@3.3.1/"}}"#);
    }

    #[test]
    fn a_cached_package_with_another_integrity_has_no_entry_file() {
        let tmp = library(&integrity(b"evil")).unwrap();
        let map = imports(tmp.path()).with_library(&serde_json::json!({}), [].into_iter()).json();
        assert_eq!(map, r#"{"imports":{"lit/":"/vendor/lit@3.3.1/"}}"#);
    }

    #[test]
    fn cached_manifest_uses_portable_package_source_label() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path().join("cache"));
        let dir = cache.package(&integrity(b"shoelace")).path().to_path_buf();
        crate::files::bounded::create_dir_all(dir.join("dist")).unwrap();
        let manifest = dir.join("dist/custom-elements.json");
        fixture::write(&manifest, r#"{"schemaVersion":"1.0.0","modules":[]}"#).unwrap();
        let pkg = serde_json::json!({"name": "@shoelace-style/shoelace", "version": "2.20.1"});
        let label =
            portable_source(&manifest, Some(&cache), Some(&(dir.join("package.json"), Ok(pkg))));
        assert_eq!(label, "@shoelace-style/shoelace@2.20.1/dist/custom-elements.json");
    }
}

#[cfg(test)]
#[cfg(feature = "tooling")]
mod scan_tests {
    use std::path::Path;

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
        let files = project_sources(tmp.path(), None, &[pattern.to_owned()]).unwrap();
        assert_eq!(!files.is_empty(), matched);
    }

    #[test]
    fn scan_explicit_template_glob_outside_templates() {
        let tmp = tempfile::tempdir().unwrap();
        let views = tmp.path().join("views/partials");
        crate::files::bounded::create_dir_all(&views).unwrap();
        fixture::write(views.join("card.hbs"), "<sl-card>").unwrap();
        let files = project_sources(tmp.path(), None, &["views/**/*.hbs".into()]).unwrap();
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
        let files = project_sources(&root, None, &[pattern.into()]).unwrap();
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
        let mentions = UsedMentions::scan_project_paths(tmp.path(), None, &scan);
        assert_eq!(
            mentions.tags(),
            &std::collections::BTreeSet::from(["sl-card".to_owned(), "sl-notice".to_owned()])
        );
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::default_layout(&[])]
    #[case::directory(&["alias/pages"])]
    #[case::glob(&["alias/pages/**/*.html"])]
    #[case::vendor_glob(&["pages/vendor/**/*.html", "pages/keep.html"])]
    #[case::nested_directory(&["alias/pages/vendor/sub", "pages/keep.html"])]
    #[case::explicit_file(&["pages/vendor/sub/ignore.html", "pages/keep.html"])]
    fn scan_excludes_vendor_aliases_under_symlinked_roots(#[case] patterns: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        crate::files::bounded::create_dir_all(root.join("pages/vendor/sub")).unwrap();
        fixture::symlink(&root, root.join("alias")).unwrap();
        fixture::symlink(root.join("pages/vendor"), root.join("vendor-alias")).unwrap();
        fixture::write(root.join("pages/vendor/sub/ignore.html"), "ignore").unwrap();
        fixture::write(root.join("pages/keep.html"), "keep").unwrap();
        let scan: Vec<_> = patterns.iter().map(|pattern| (*pattern).to_owned()).collect();
        let files = project_sources(&root, Some(Path::new("vendor-alias")), &scan).unwrap();
        assert_eq!(files, [SourceFile { kind: Html, text: "keep".to_owned() }]);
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
        let defaults = project_sources(root, None, &[]).unwrap();
        assert_eq!(
            defaults.iter().map(|f| (f.kind, f.text.as_str())).collect::<Vec<_>>(),
            [(Rust, "first"), (Html, "middle"), (Rust, "last")]
        );
        let patterns = ["templates/**", "src/*.rs", "templates/z.rs"].map(String::from);
        assert_eq!(project_sources(root, None, &patterns).unwrap(), defaults);
    }

    #[test]
    fn scan_templates_excludes_explicit_binary_before_reading() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("templates");
        fixture::create_dir(&dir).unwrap();
        let logo = dir.join("logo.png");
        fixture::write(&logo, [0xff, 0xfe]).unwrap();
        assert_eq!(project_sources(tmp.path(), None, &["templates/logo.png".into()]).unwrap(), []);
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
        let err = project_sources(root, None, &scan).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(
            UsedMentions::scan_project_paths(root, None, &scan).matches("x-card", "XCard", "Card")
        );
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
        let err = project_sources(root, None, &scan).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotADirectory);
        assert!(err.to_string().contains(&root.join(failed).display().to_string()));
        assert!(
            UsedMentions::scan_project_paths(root, None, &scan).matches("x-card", "XCard", "Card")
        );
    }

    #[test]
    fn missing_scan_targets_and_unmatched_globs_still_allow_pruning() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fixture::write(root.join("app.rs"), "XButton").unwrap();
        let scan = ["app.rs", "extra.rs", "missing/*.rs", "**/unmatched.rs"].map(String::from);
        let mentions = UsedMentions::scan_project_paths(root, None, &scan);
        assert!(mentions.matches("x-button", "XButton", "Button"));
        assert!(!mentions.matches("x-card", "XCard", "Card"));
    }

    #[test]
    fn oversized_text_scan_reports_path_and_disables_pruning() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("page.html");
        fixture::sparse(&path, 64 * 1024 * 1024 + 1).unwrap();
        let err = project_sources(tmp.path(), None, &["*.html".into()]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::FileTooLarge);
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(UsedMentions::scan_project(tmp.path(), None).matches("x-tag", "XTag", "Tag"));
    }

    #[test]
    fn scan_project_paths_reads_custom_directories_and_globs_and_keeps_default_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        crate::files::bounded::create_dir_all(root.join("src")).unwrap();
        crate::files::bounded::create_dir_all(root.join("crates/pages/src")).unwrap();
        crate::files::bounded::create_dir_all(root.join("crates/pages/views")).unwrap();
        crate::files::bounded::create_dir_all(root.join("crates/other/src")).unwrap();
        crate::files::bounded::create_dir_all(root.join("public/vendor")).unwrap();

        fixture::write(root.join("src/main.rs"), "let _ = \"sl-default\";\n").unwrap();
        fixture::write(root.join("crates/pages/src/lib.rs"), "use ui::SlPage;\n").unwrap();
        fixture::write(root.join("crates/pages/views/card.jinja"), "<sl-template></sl-template>\n")
            .unwrap();
        fixture::write(root.join("crates/other/src/lib.rs"), "use ui::SlIgnoredCrate;\n").unwrap();
        fixture::write(root.join("public/vendor/skip.html"), "<sl-vendored></sl-vendored>\n")
            .unwrap();

        let default = UsedMentions::scan_project(root, Some(Path::new("public/vendor")));
        assert!(default.tags().contains("sl-default"));
        assert!(!default.idents().contains("SlPage"));
        assert!(!default.tags().contains("sl-template"));
        assert!(!default.tags().contains("sl-vendored"));

        let custom = UsedMentions::scan_project_paths(
            root,
            Some(Path::new("public/vendor")),
            &["src".to_owned(), "crates/pages/views".to_owned(), "crates/p*/src".to_owned()],
        );
        assert!(custom.tags().contains("sl-default"));
        assert!(custom.idents().contains("SlPage"));
        assert!(custom.tags().contains("sl-template"));
        assert!(!custom.idents().contains("SlIgnoredCrate"));
        assert!(!custom.tags().contains("sl-vendored"));
    }
}
