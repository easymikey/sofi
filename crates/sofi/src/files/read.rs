//! Reading the inputs of a run: the manifest, the package.json next to it,
//! the pins and the declaration files its types come from.
#![expect(clippy::disallowed_methods, reason = "the files module reads the disk and env")]
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use sofi_types::pin::Pins;
#[cfg(feature = "packages")]
use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::Pin,
};

#[cfg(feature = "packages")]
use crate::packages::{Cache, env_path, sofi_toml_pins};
#[cfg(feature = "packages")]
use crate::plan::import_map::CachedPackage;
use crate::{
    Diagnostic, Error, ImportBase, Input,
    manifest::cem::Manifest,
    manifest::declarations::{self, LoadedDeclarations},
    packages::exports::{self, DeclarationSources, Library, Packages, dir_or_here},
    plan::import_map::Imports,
};

/// What [`Elements::generate`](crate::Elements::generate) reads.
pub(crate) struct Inputs<'a> {
    /// Portable label for the manifest in generated file headers.
    pub(crate) source: String,
    /// The manifest parsed once, or why it is malformed, which generation
    /// reports.
    pub(crate) manifest: Result<ManifestInputs<'a>, Error>,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PackageJson>,
    /// CSS source files read for `pub mod tokens`.
    pub(crate) tokens_css: Vec<String>,
    /// Inputs to track besides the manifest and its package.json, including absent paths.
    pub(crate) tracked: Vec<Input>,
}

/// A manifest that parsed, with what depends on it.
pub(crate) struct ManifestInputs<'a> {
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
    pub(crate) imports: Imports,
}

/// The manifest, the package.json next to it (when readable) and the
/// directory of `.d.ts` files.
pub(crate) fn read<'a>(
    (allocator, manifest): (&'a Allocator, &Path),
    (types, tokens): (Option<&Path>, &[PathBuf]),
    import_base: Option<&ImportBase>,
    packages: Packages<'_>,
) -> Result<Inputs<'a>, Error> {
    #[cfg(feature = "packages")]
    let cache = packages.cache.cloned().or_else(Cache::user);
    let text = std::fs::read_to_string(manifest)
        .map_err(|source| Error::Read { path: manifest.to_path_buf(), source })?;
    let manifest_dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    // A leading `..` of a relative path is not a place on its own, so the paths
    // that reach it are absolute.
    let absolute = |path: &Path| {
        std::path::absolute(dir_or_here(path))
            .map_err(|source| Error::Read { path: path.to_path_buf(), source })
    };
    let absolute_manifest_dir = absolute(&manifest_dir)?;
    // One package.json and one set of pins serve both the import map and the types.
    let library_package_json = owning_package_json(manifest);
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
    let manifest_inputs = serde_json::from_str(&text)
        .map(|cem: Manifest| {
            let (declarations, cache_diagnostics) = exports::declarations(
                allocator,
                exports::PackageRoots { types: &types_dir, manifest: &absolute_manifest_dir },
                declarations::entries(&types_dir, &cem),
                &scope,
            );
            ManifestInputs { manifest: cem, declarations, cache_diagnostics }
        })
        .map_err(|source| Error::Json { path: manifest.to_path_buf(), source });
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
        .map(|path| {
            std::fs::read_to_string(path)
                .map_err(|source| Error::Read { path: path.clone(), source })
        })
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
    manifest_inputs: Option<&'a ManifestInputs<'_>>,
    config: Option<&'a (PathBuf, Pins)>,
) -> impl Iterator<Item = Input> + 'a {
    let adjacent_path = manifest.with_file_name("package.json");
    manifest_inputs
        .into_iter()
        .flat_map(|inputs| inputs.declarations.graph.absent_files().cloned())
        .chain(std::fs::metadata(&adjacent_path).is_err().then_some(adjacent_path))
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
    package_json: Option<&(PathBuf, serde_json::Result<serde_json::Value>)>,
) -> String {
    let Some(rel) = cached_manifest_rel(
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

fn cached_manifest_rel(
    manifest: &Path,
    #[cfg(feature = "packages")] cache: Option<&Cache>,
) -> Option<String> {
    if manifest.is_relative() {
        return None;
    }
    #[cfg(feature = "packages")]
    {
        cache
            .and_then(|cache| npm_cache_rel(manifest, &cache.npm()))
            .or_else(|| npm_layout_rel(manifest))
    }
    #[cfg(not(feature = "packages"))]
    {
        npm_layout_rel(manifest)
    }
}

#[cfg(feature = "packages")]
fn npm_cache_rel(manifest: &Path, npm_dir: &Path) -> Option<String> {
    let under = manifest.strip_prefix(npm_dir).ok().map(Path::to_path_buf).or_else(|| {
        let real_manifest = std::fs::canonicalize(manifest).ok()?;
        let real_npm = std::fs::canonicalize(npm_dir).ok()?;
        real_manifest.strip_prefix(real_npm).ok().map(Path::to_path_buf)
    })?;
    let mut parts = under.components();
    let _alg = parts.next()?;
    let _hex = parts.next()?;
    Some(slashed_components(parts))
}

fn npm_layout_rel(manifest: &Path) -> Option<String> {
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
            canonical_manifest_dir: std::fs::canonicalize(dir_or_here(manifest_dir)).ok(),
            packages,
        }
    }

    #[cfg(not(feature = "packages"))]
    fn new(manifest_dir: &Path) -> Self {
        Self {
            manifest_dir: manifest_dir.to_path_buf(),
            canonical_manifest_dir: std::fs::canonicalize(dir_or_here(manifest_dir)).ok(),
            packages: Vec::new(),
        }
    }

    /// `file` as a run reports it.
    fn input(&self, file: &Path) -> Input {
        std::fs::canonicalize(file)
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
            .zip(std::fs::canonicalize(file).ok())
            .and_then(|(dir, real)| relative(dir, &real))
            .map(|path| self.manifest_dir.join(path))
            .unwrap_or_else(|| file.to_path_buf())
    }
}

/// The canonical directory the `cache` holds `pin` in, with the package, when
/// it is there.
#[cfg(feature = "packages")]
fn cached_input(cache: &Cache, (name, pin): (&PackageName, &Pin)) -> Option<(PathBuf, Input)> {
    let dir = std::fs::canonicalize(cache.package(&pin.integrity).path()).ok()?;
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

/// The package.json of the library `manifest` belongs to: the one next to it,
/// or the nearest above whose `customElements` names the manifest.
fn owning_package_json(
    manifest: &Path,
) -> Option<(PathBuf, serde_json::Result<serde_json::Value>)> {
    let next_to = manifest.with_file_name("package.json");
    std::fs::read_to_string(&next_to)
        .ok()
        .map(|text| (next_to, serde_json::from_str(&text)))
        .or_else(|| declaring_package_json(manifest).map(|(path, value)| (path, Ok(value))))
}

/// The nearest package.json above the directory of `manifest` whose
/// `customElements` names it.
fn declaring_package_json(manifest: &Path) -> Option<(PathBuf, serde_json::Value)> {
    let absolute = std::path::absolute(manifest).ok()?;
    absolute.ancestors().skip(2).find_map(|dir| {
        let path = dir.join("package.json");
        let text = std::fs::read_to_string(&path).ok()?;
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        let declared = value.get("customElements")?.as_str()?;
        (dir.join(declared.trim_start_matches("./")) == absolute).then_some((path, value))
    })
}

/// The import map entries of the packages `pins` names, with the package.json
/// files of the `cache` that hold the integrity the pins name.
#[cfg(feature = "packages")]
fn read_imports(
    import_base: Option<&ImportBase>,
    pins: Option<&Pins>,
    cache: Option<&Cache>,
) -> Result<Imports, Error> {
    import_base
        .map(|base| pins_imports(pins, base, cache))
        .transpose()
        .map(Option::unwrap_or_default)
}

#[cfg(not(feature = "packages"))]
fn read_imports(import_base: Option<&ImportBase>, pins: Option<&Pins>) -> Result<Imports, Error> {
    import_base.map(|base| pins_imports(pins, base)).transpose().map(Option::unwrap_or_default)
}

#[cfg(feature = "packages")]
fn pins_imports(
    pins: Option<&Pins>,
    base: &ImportBase,
    cache: Option<&Cache>,
) -> Result<Imports, Error> {
    let read =
        |_: &PackageName, pin: &Pin| cache.map(|cache| cached(cache, pin)).unwrap_or(Ok(None));
    pins.map(|pins| Imports::of_pins(pins, read, base.clone()))
        .unwrap_or_else(|| Ok(Imports { base: base.clone(), ..Imports::default() }))
}

#[cfg(not(feature = "packages"))]
fn pins_imports(pins: Option<&Pins>, base: &ImportBase) -> Result<Imports, Error> {
    pins.map(|pins| Imports::of_pins(pins, |_, _| Ok(None), base.clone()))
        .unwrap_or_else(|| Ok(Imports { base: base.clone(), ..Imports::default() }))
}

/// The JSON document at `path`, when it reads and parses.
pub(crate) fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The package.json of `pin` in the `cache` and the files beside it, when the
/// cache holds the package under the integrity the pin names; its directory
/// that cannot be listed is an error.
#[cfg(feature = "packages")]
fn cached(cache: &Cache, pin: &Pin) -> Result<Option<CachedPackage>, Error> {
    let dir = cache.package(&pin.integrity);
    let package_json = dir.path().join("package.json");
    read_json(&package_json)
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
            let types_dir = std::fs::canonicalize(dir.join(types).parent()?).ok()?;
            let manifest_dir = std::fs::canonicalize(dir_or_here(dir)).ok()?;
            types_dir.starts_with(manifest_dir).then_some(types_dir)
        })
        .unwrap_or_else(|| dir.to_path_buf())
}

/// The directory cargo gives a build script: the `OUT_DIR` environment
/// variable.
pub(crate) fn out_dir() -> Result<PathBuf, Error> {
    std::env::var_os("OUT_DIR").map(PathBuf::from).ok_or(Error::OutDir)
}

/// Collects project source files under `root` using custom `scan` paths/globs when non-empty,
/// or the default project layout (`src/**/*.rs`, `templates/**/*`, `**/*.html`) when empty,
/// skipping `target/`, `.git/`, `node_modules/`, `.unlazy/`, `skip_vendor_dir`, and files
/// starting with `// Generated by sofi`.
#[cfg(feature = "tooling")]
pub(crate) fn project_sources_with_scan(
    root: &Path,
    skip_vendor_dir: Option<&Path>,
    scan: &[String],
) -> Vec<crate::used::SourceFile> {
    use crate::used::{SourceFile, SourceKind};
    let canonical_skip = skip_vendor_dir.and_then(|dir| std::fs::canonicalize(dir).ok());
    let raw_skip = skip_vendor_dir
        .map(|dir| if dir.is_absolute() { dir.to_path_buf() } else { root.join(dir) });
    let skip = (raw_skip.as_deref(), canonical_skip.as_deref());
    let collected: std::collections::BTreeMap<PathBuf, SourceKind> = if scan.is_empty() {
        let mut map = std::collections::BTreeMap::new();
        collect_source_dir(root, root, skip, &mut map);
        map
    } else {
        scan.iter().flat_map(|pattern| scan_entry(root, pattern, skip)).collect()
    };
    collected
        .into_iter()
        .filter_map(|(path, kind)| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some(SourceFile { kind, text })
        })
        .collect()
}

#[cfg(feature = "tooling")]
fn scan_target_path(root: &Path, trimmed: &str) -> PathBuf {
    if trimmed == "." { root.to_path_buf() } else { root.join(trimmed) }
}

#[cfg(feature = "tooling")]
fn scan_entry(
    root: &Path,
    pattern: &str,
    skip: (Option<&Path>, Option<&Path>),
) -> Vec<(PathBuf, crate::used::SourceKind)> {
    let normalized = pattern.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Vec::new();
    }
    if !trimmed.contains(['*', '?']) {
        return scan_target(&scan_target_path(root, trimmed), skip);
    }
    let segments: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    let prefix_len = segments.iter().take_while(|seg| !seg.contains(['*', '?'])).count();
    let (prefix_segs, _) = segments.split_at_checked(prefix_len).unwrap_or((&[], &[]));
    let base_dir = prefix_segs.iter().fold(root.to_path_buf(), |path, seg| path.join(seg));
    let prefix_rel = prefix_segs.join("/");
    let compiled: Vec<_> = segments
        .into_iter()
        .map(|segment| match segment {
            "**" => GlobSegment::Recursive,
            name => GlobSegment::Name(wildmatch::WildMatch::new(name)),
        })
        .collect();
    scan_glob_dir(&base_dir, &prefix_rel, &compiled, skip)
}

#[cfg(feature = "tooling")]
fn scan_target(
    target: &Path,
    skip: (Option<&Path>, Option<&Path>),
) -> Vec<(PathBuf, crate::used::SourceKind)> {
    match std::fs::metadata(target) {
        Ok(meta) if meta.is_file() => {
            scan_file_kind(target).map(|kind| (target.to_path_buf(), kind)).into_iter().collect()
        }
        Ok(meta) if meta.is_dir() && !should_skip_source_dir(target, skip) => {
            scan_dir(target, skip)
        }
        Ok(_) | Err(_) => Vec::new(),
    }
}

#[cfg(feature = "tooling")]
fn scan_dir(
    dir: &Path,
    skip: (Option<&Path>, Option<&Path>),
) -> Vec<(PathBuf, crate::used::SourceKind)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| scan_dir_entry(&entry, skip))
        .collect()
}

#[cfg(feature = "tooling")]
fn scan_dir_entry(
    entry: &std::fs::DirEntry,
    skip: (Option<&Path>, Option<&Path>),
) -> Vec<(PathBuf, crate::used::SourceKind)> {
    let path = entry.path();
    let Ok(file_type) = entry.file_type() else {
        return Vec::new();
    };
    if file_type.is_dir() && !should_skip_source_dir(&path, skip) {
        scan_dir(&path, skip)
    } else if file_type.is_file() {
        scan_file_kind(&path).map(|kind| (path, kind)).into_iter().collect()
    } else {
        Vec::new()
    }
}

#[cfg(feature = "tooling")]
enum GlobSegment {
    Recursive,
    Name(wildmatch::WildMatch),
}

#[cfg(feature = "tooling")]
fn scan_glob_dir(
    dir: &Path,
    rel: &str,
    pat: &[GlobSegment],
    skip: (Option<&Path>, Option<&Path>),
) -> Vec<(PathBuf, crate::used::SourceKind)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| scan_glob_entry(&entry, rel, pat, skip))
        .collect()
}

#[cfg(feature = "tooling")]
fn scan_glob_entry(
    entry: &std::fs::DirEntry,
    rel: &str,
    pat: &[GlobSegment],
    skip: (Option<&Path>, Option<&Path>),
) -> Vec<(PathBuf, crate::used::SourceKind)> {
    let path = entry.path();
    let Ok(file_type) = entry.file_type() else {
        return Vec::new();
    };
    let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
        return Vec::new();
    };
    let entry_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
    let entry_segs: Vec<&str> = entry_rel.split('/').collect();
    let matched = match_glob_segments(pat, &entry_segs);
    match (file_type.is_dir(), file_type.is_file()) {
        (true, _) if should_skip_source_dir(&path, skip) => Vec::new(),
        (true, _) if matched => scan_dir(&path, skip),
        (true, _) => scan_glob_dir(&path, &entry_rel, pat, skip),
        (_, true) if matched => {
            scan_file_kind(&path).map(|kind| (path, kind)).into_iter().collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(feature = "tooling")]
fn match_glob_segments(mut pat: &[GlobSegment], mut path: &[&str]) -> bool {
    let mut retry = None;
    while let [name, tail @ ..] = path {
        (pat, path, retry) = match (pat, retry) {
            // Only the latest ** needs to grow: it can absorb any earlier shift.
            ([GlobSegment::Recursive, rest @ ..], _) => (rest, path, Some((pat, tail))),
            ([GlobSegment::Name(p), rest @ ..], _) if p.matches(name) => (rest, tail, retry),
            (_, Some((star, next))) => (star, next, None),
            (_, None) => return false,
        };
    }
    pat.iter().all(|segment| matches!(segment, GlobSegment::Recursive))
}

#[cfg(feature = "tooling")]
fn scan_file_kind(path: &Path) -> Option<crate::used::SourceKind> {
    use crate::used::SourceKind;
    match path.extension().and_then(std::ffi::OsStr::to_str) {
        Some("rs") => Some(SourceKind::Rust),
        Some("html" | "htm" | "askama" | "jinja" | "jinja2" | "j2" | "tera") => {
            Some(SourceKind::Html)
        }
        _ if path.components().any(|part| part.as_os_str() == "templates") => {
            Some(SourceKind::Html)
        }
        _ => None,
    }
}

#[cfg(feature = "tooling")]
fn collect_source_dir(
    root: &Path,
    dir: &Path,
    skip: (Option<&Path>, Option<&Path>),
    out: &mut std::collections::BTreeMap<PathBuf, crate::used::SourceKind>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        visit_source_entry(root, &entry, skip, out);
    }
}

#[cfg(feature = "tooling")]
fn visit_source_entry(
    root: &Path,
    entry: &std::fs::DirEntry,
    skip: (Option<&Path>, Option<&Path>),
    out: &mut std::collections::BTreeMap<PathBuf, crate::used::SourceKind>,
) {
    let path = entry.path();
    let Ok(file_type) = entry.file_type() else {
        return;
    };
    if file_type.is_dir() && !should_skip_source_dir(&path, skip) {
        collect_source_dir(root, &path, skip, out);
        return;
    }
    if file_type.is_dir() || !file_type.is_file() {
        return;
    }
    if let Some(kind) = source_kind(root, &path) {
        out.insert(path, kind);
    }
}

#[cfg(feature = "tooling")]
fn source_kind(root: &Path, path: &Path) -> Option<crate::used::SourceKind> {
    use crate::used::SourceKind;
    let rel = path.strip_prefix(root).ok()?;
    let ext = path.extension().and_then(|e| e.to_str());
    if rel.starts_with("templates") || ext == Some("html") {
        Some(SourceKind::Html)
    } else if rel.starts_with("src") && ext == Some("rs") {
        Some(SourceKind::Rust)
    } else {
        None
    }
}

#[cfg(feature = "tooling")]
fn should_skip_source_dir(
    dir: &Path,
    (raw_skip, canonical_skip): (Option<&Path>, Option<&Path>),
) -> bool {
    let skipped_name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "target" | ".git" | "node_modules" | ".unlazy"));
    if skipped_name || raw_skip.is_some_and(|skip| dir == skip) {
        return true;
    }
    canonical_skip.is_some_and(|skip| std::fs::canonicalize(dir).is_ok_and(|real| real == skip))
}

#[cfg(test)]
#[cfg(feature = "packages")]
mod tests {
    use super::*;
    use crate::test_support::integrity;
    use sofi_types::integrity::Integrity;

    /// A library in a temporary directory whose sofi.toml pins lit 3.3.1 by the
    /// integrity of its tarball `lit 3.3.1`, and a cache that holds a package
    /// under the integrity `cached_integrity`.
    fn library(cached_integrity: &Integrity) -> std::io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        let pinned_integrity = integrity(b"lit 3.3.1");
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!(
                "[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{pinned_integrity}\" }}\n"
            ),
        )?;
        let package_json = r#"{ "main": "index.js" }"#;
        let dir = Cache::new(tmp.path().join("cache")).package(cached_integrity);
        dir.store(|into| std::fs::write(into.join("package.json"), package_json))?;
        Ok(tmp)
    }

    fn imports(dir: &Path) -> Imports {
        let cache = Cache::new(dir.join("cache"));
        let pins = sofi_toml_pins(dir).unwrap().map(|(_, pins)| pins);
        pins_imports(pins.as_ref(), &ImportBase::default(), Some(&cache)).unwrap()
    }

    #[test]
    fn a_file_is_shown_relative_to_the_manifest_directory_as_given() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("lib/dist")).unwrap();
        std::fs::write(tmp.path().join("lib/dist/x.d.ts"), "").unwrap();
        std::fs::write(tmp.path().join("sofi.toml"), "").unwrap();
        let real = |path: &str| std::fs::canonicalize(tmp.path().join(path)).unwrap();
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
        std::fs::write(tmp.path().join("package.json"), "{}").unwrap();
        std::fs::write(tmp.path().join("x.d.ts"), declarations).unwrap();
        let manifest = tmp.path().join("custom-elements.json");
        let modules =
            r#"{"schemaVersion":"1.0.0","modules":[{"kind":"javascript-module","path":"x.js"}]}"#;
        std::fs::write(&manifest, modules).unwrap();
        let pin = Pin { version: "3.3.1".parse().unwrap(), integrity: integrity(b"lit 3.3.1") };
        let pins = Pins::from_iter([("lit".parse().unwrap(), pin)]);
        let cache = Cache::new(tmp.path().join("cache"));
        let packages = Packages { cache: Some(&cache), pins: Some(&pins) };
        let allocator = Allocator::default();
        let inputs =
            read((&allocator, &manifest), (None, &[]), Some(&ImportBase::default()), packages)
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
        std::fs::create_dir_all(dir.join("dist")).unwrap();
        let manifest = dir.join("dist/custom-elements.json");
        std::fs::write(&manifest, r#"{"schemaVersion":"1.0.0","modules":[]}"#).unwrap();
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

    use crate::used::UsedMentions;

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
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        let files = super::project_sources_with_scan(tmp.path(), None, &[pattern.to_owned()]);
        assert_eq!(!files.is_empty(), matched);
    }

    #[test]
    fn scan_project_paths_reads_custom_directories_and_globs_and_keeps_default_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("crates/pages/src")).unwrap();
        std::fs::create_dir_all(root.join("crates/pages/views")).unwrap();
        std::fs::create_dir_all(root.join("crates/other/src")).unwrap();
        std::fs::create_dir_all(root.join("public/vendor")).unwrap();

        std::fs::write(root.join("src/main.rs"), "let _ = \"sl-default\";\n").unwrap();
        std::fs::write(root.join("crates/pages/src/lib.rs"), "use ui::SlPage;\n").unwrap();
        std::fs::write(
            root.join("crates/pages/views/card.askama"),
            "<sl-template></sl-template>\n",
        )
        .unwrap();
        std::fs::write(root.join("crates/other/src/lib.rs"), "use ui::SlIgnoredCrate;\n").unwrap();
        std::fs::write(root.join("public/vendor/skip.html"), "<sl-vendored></sl-vendored>\n")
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
