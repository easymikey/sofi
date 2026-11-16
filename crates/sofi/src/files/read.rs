//! Reading the inputs of a run: the manifest, the package.json next to it,
//! the lock and the declaration files its types come from.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use crate::{
    Diagnostic, Error, ImportBase, Input,
    manifest::cem::Manifest,
    manifest::declarations::{self, Declarations},
    packages::{
        Cache, Lock,
        exports::{self, Library, Packages, Scope, dir_or_here},
    },
    plan::import_map::Imports,
};

/// What [`Elements::generate`](crate::Elements::generate) reads.
pub(crate) struct Inputs {
    /// The manifest parsed once, or why it is malformed, which generation
    /// reports.
    pub(crate) manifest: Result<Parsed, Error>,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PackageJson>,
    /// The `.d.ts` files, the lock and the cached package.json files read,
    /// sorted, as a run reports them.
    pub(crate) read_files: Vec<Input>,
}

/// A manifest that parsed, with what depends on it.
pub(crate) struct Parsed {
    pub(crate) manifest: Manifest,
    /// The `.d.ts` files the manifest's types come from.
    pub(crate) declarations: Declarations,
    /// Locked packages the cache lacks, reported once generation ran.
    pub(crate) missing: Vec<Diagnostic>,
}

/// A package.json that was read, parsed once.
pub(crate) struct PackageJson {
    /// Where it is, relative to the manifest's directory as the manifest's
    /// path was given.
    pub(crate) path: PathBuf,
    /// The document, or what the JSON parser says about it.
    pub(crate) value: Result<serde_json::Value, String>,
    /// The import map of the library's dependencies.
    pub(crate) imports: Imports,
}

/// The manifest, the package.json next to it (when readable) and the
/// directory of `.d.ts` files.
pub(crate) fn read(
    manifest: &Path,
    types: Option<&Path>,
    base: &ImportBase,
    packages: Packages<'_>,
) -> Result<Inputs, Error> {
    let cache = packages.cache.cloned().or_else(Cache::user);
    let text = std::fs::read_to_string(manifest)
        .map_err(|source| Error::Read { path: manifest.to_path_buf(), source })?;
    let shown = manifest.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let places = Places::new(&shown, cache.as_ref());
    // A leading `..` of a relative path is not a place on its own, so the paths
    // that reach it are absolute.
    let absolute = |path: &Path| {
        std::path::absolute(dir_or_here(path))
            .map_err(|source| Error::Read { path: path.to_path_buf(), source })
    };
    let dir = absolute(&shown)?;
    // One package.json and one lock serve both the import map and the types.
    let owning: Option<(PathBuf, Result<serde_json::Value, String>)> =
        owning_package_json(manifest).map(|(path, raw)| {
            (path, serde_json::from_str(&raw).map_err(|problem| problem.to_string()))
        });
    // The types sit relative to a package.json next to the manifest only.
    let adjacent = owning
        .as_ref()
        .filter(|(path, _)| *path == manifest.with_file_name("package.json"))
        .and_then(|(_, value)| value.as_ref().ok());
    let package = types.map_or_else(|| Ok(types_dir(adjacent, &dir)), absolute)?;
    // The lock is the nearest package-lock.json above the types, else above
    // the manifest.
    let lock = packages.pins.map(Lock::Pins).or_else(|| {
        nearest_lock([package.as_path(), dir.as_path()].into_iter().flat_map(Path::ancestors))
    });
    let library_root = owning.as_ref().and_then(|(path, _)| absolute(path.parent()?).ok());
    let library = owning
        .as_ref()
        .zip(library_root.as_deref())
        .and_then(|((_, value), root)| Some(Library { root, package_json: value.as_ref().ok()? }));
    let scope = Scope { library, lock: lock.as_ref(), cache: cache.as_ref() };
    let parsed = serde_json::from_str(&text)
        .map(|cem: Manifest| {
            let (declarations, missing) = exports::declarations(
                &package,
                &dir,
                declarations::entries(&package, &cem),
                &scope,
            );
            Parsed { manifest: cem, declarations, missing }
        })
        .map_err(|source| Error::Json { path: manifest.to_path_buf(), source });
    let package_json = owning.map(|(path, value)| PackageJson {
        path: places.shown(&path),
        value,
        imports: lock_imports(lock.as_ref(), base, cache.as_ref()),
    });
    let read_files = parsed
        .iter()
        .flat_map(|parsed| parsed.declarations.read_files())
        .chain(package_json.iter().flat_map(|found| found.imports.read_files.iter().cloned()))
        .map(|file| places.input(&file))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(Inputs { manifest: parsed, package_json, read_files })
}

/// How a run names the files it read, so its report holds no path of the
/// machine it ran on: a file of a cached package by the package, any other
/// relative to the manifest's directory as the manifest's path was given.
struct Places {
    /// The manifest's directory as given.
    given: PathBuf,
    /// The manifest's directory, canonical.
    real: Option<PathBuf>,
    /// The packages directory of the cache, canonical.
    cache: Option<PathBuf>,
}

impl Places {
    fn new(given: &Path, cache: Option<&Cache>) -> Self {
        Self {
            given: given.to_path_buf(),
            real: std::fs::canonicalize(dir_or_here(given)).ok(),
            cache: cache.and_then(|cache| std::fs::canonicalize(cache.npm()).ok()),
        }
    }

    /// `file` as a run reports it.
    fn input(&self, file: &Path) -> Input {
        std::fs::canonicalize(file)
            .ok()
            .zip(self.cache.as_deref())
            .and_then(|(real, cache)| real.strip_prefix(cache).ok().and_then(cached_package))
            .unwrap_or_else(|| Input::Project { path: self.shown(file) })
    }

    /// `file` relative to the manifest's directory as given; as it is when
    /// that directory was given absolute.
    fn shown(&self, file: &Path) -> PathBuf {
        self.real
            .as_deref()
            .filter(|_| self.given.is_relative())
            .zip(std::fs::canonicalize(file).ok())
            .and_then(|(dir, real)| relative(dir, &real))
            .map_or_else(|| file.to_path_buf(), |path| self.given.join(path))
    }
}

/// The path from `dir` to `file`, both canonical: `..` up to the first
/// directory above `dir` that holds `file`, then down.
fn relative(dir: &Path, file: &Path) -> Option<PathBuf> {
    dir.ancestors().enumerate().find_map(|(up, above)| {
        let rest = file.strip_prefix(above).ok()?;
        Some(std::iter::repeat_n(Path::new(".."), up).collect::<PathBuf>().join(rest))
    })
}

/// The package a path under the packages directory of the cache lies in:
/// `<name>@<version>/...` or `@scope/<name>@<version>/...`.
fn cached_package(rest: &Path) -> Option<Input> {
    let parts: Vec<&str> =
        rest.components().filter_map(|part| part.as_os_str().to_str()).take(2).collect();
    let package = match parts.as_slice() {
        [scope, name] if scope.starts_with('@') => format!("{scope}/{name}"),
        [name, ..] => (*name).to_owned(),
        [] => return None,
    };
    let (name, version) = package.rsplit_once('@').filter(|(name, _)| !name.is_empty())?;
    Some(Input::Cached { name: name.to_owned(), version: version.to_owned() })
}

/// The package.json of the library `manifest` belongs to: the one next to it,
/// or the nearest above whose `customElements` names the manifest.
fn owning_package_json(manifest: &Path) -> Option<(PathBuf, String)> {
    let next_to = manifest.with_file_name("package.json");
    std::fs::read_to_string(&next_to)
        .ok()
        .map(|text| (next_to, text))
        .or_else(|| declaring_package_json(manifest))
}

/// The nearest package.json above the directory of `manifest` whose
/// `customElements` names it.
fn declaring_package_json(manifest: &Path) -> Option<(PathBuf, String)> {
    let absolute = std::path::absolute(manifest).ok()?;
    absolute.ancestors().skip(2).find_map(|dir| {
        let path = dir.join("package.json");
        let text = std::fs::read_to_string(&path).ok()?;
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        let declared = value.get("customElements")?.as_str()?;
        (dir.join(declared.trim_start_matches("./")) == absolute).then_some((path, text))
    })
}

/// The import map entries of the packages `lock` names, with the package.json
/// files of the `cache` that hold the integrity the lock names.
fn lock_imports(lock: Option<&Lock<'_>>, base: &ImportBase, cache: Option<&Cache>) -> Imports {
    lock.map_or_else(
        || Imports { base: base.clone(), ..Imports::default() },
        |lock| {
            let imports = Imports::of_lock(
                lock,
                |name, version| cached(lock, cache?, (name, version)),
                base.clone(),
            );
            Imports {
                read_files: lock
                    .path()
                    .map(Path::to_path_buf)
                    .into_iter()
                    .chain(imports.read_files)
                    .collect(),
                ..imports
            }
        },
    )
}

/// The package-lock.json in the first of `dirs` where it reads and parses.
fn nearest_lock<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> Option<Lock<'static>> {
    dirs.into_iter().map(|at| at.join("package-lock.json")).find_map(|path| {
        let value = read_json(&path)?;
        Some(Lock::File { path, value })
    })
}

/// The JSON document at `path`, when it reads and parses.
pub(crate) fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The path and the document of the package.json of `name` at `version` in
/// the `cache`, when the cached package holds the integrity `lock` names.
fn cached(
    lock: &Lock<'_>,
    cache: &Cache,
    (name, version): (&str, &str),
) -> Option<(PathBuf, serde_json::Value)> {
    // An entry without integrity (a link) has nothing to check the cache against.
    let (_, integrity) = lock.locked(name)?;
    let path = cache
        .package(name, version)
        .filter(|dir| integrity.is_none_or(|integrity| dir.verified(integrity)))?
        .path()
        .join("package.json");
    let value = read_json(&path)?;
    Some((path, value))
}

/// The directory of the `.d.ts` entry point that package.json names, else
/// `dir`; also `dir` when the directory, with symlinks followed, is outside
/// `dir`.
fn types_dir(package_json: Option<&serde_json::Value>, dir: &Path) -> PathBuf {
    package_json
        .and_then(|value| {
            let types = ["types", "typings"]
                .iter()
                .find_map(|key| value.get(key)?.as_str().map(str::to_owned))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::integrity;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A library in a temporary directory whose lock names lit 3.3.1 by the
    /// integrity of its tarball `lit 3.3.1`, and a cache where lit holds `held`.
    fn library(held: &str) -> std::io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        let real = integrity(b"lit 3.3.1");
        std::fs::write(
            tmp.path().join("package-lock.json"),
            format!(
                r#"{{ "packages": {{ "node_modules/lit": {{ "version": "3.3.1", "integrity": "{real}" }} }} }}"#
            ),
        )?;
        let lit = Cache::new(tmp.path().join("cache"))
            .package("lit", "3.3.1")
            .ok_or_else(|| std::io::Error::other("name"))?;
        let package_json = r#"{ "main": "index.js" }"#;
        lit.install(held, |into| std::fs::write(into.join("package.json"), package_json))?;
        Ok(tmp)
    }

    fn imports(dir: &Path) -> Imports {
        let cache = Cache::new(dir.join("cache"));
        lock_imports(nearest_lock(dir.ancestors()).as_ref(), &ImportBase::default(), Some(&cache))
    }

    #[test]
    fn a_file_is_shown_relative_to_the_manifest_directory_as_given() -> TestResult {
        let tmp = tempfile::tempdir()?;
        std::fs::create_dir_all(tmp.path().join("lib/dist"))?;
        std::fs::write(tmp.path().join("lib/dist/x.d.ts"), "")?;
        std::fs::write(tmp.path().join("package-lock.json"), "{}")?;
        let real = |path: &str| std::fs::canonicalize(tmp.path().join(path));
        let places = Places { given: PathBuf::from("lib"), real: Some(real("lib")?), cache: None };
        assert_eq!(places.shown(&real("lib/dist/x.d.ts")?), Path::new("lib/dist/x.d.ts"));
        assert_eq!(
            places.shown(&real("package-lock.json")?),
            Path::new("lib/../package-lock.json")
        );
        Ok(())
    }

    /// The cached package `name` at `version`, as a run reports it.
    fn package(name: &str, version: &str) -> Input {
        Input::Cached { name: name.to_owned(), version: version.to_owned() }
    }

    #[test]
    fn a_cached_file_is_named_by_its_package() {
        let cached = |path: &str| cached_package(Path::new(path));
        assert_eq!(cached("lit@3.3.1/index.d.ts"), Some(package("lit", "3.3.1")));
        assert_eq!(
            cached("@lit/reactive-element@2.0.0/x.d.ts"),
            Some(package("@lit/reactive-element", "2.0.0"))
        );
        assert_eq!(cached("@lit"), None);
        assert_eq!(cached(""), None);
    }

    #[test]
    fn the_map_names_the_lock_and_the_cached_package_json_it_read() -> TestResult {
        let tmp = library(&integrity(b"lit 3.3.1"))?;
        assert_eq!(
            imports(tmp.path()).read_files,
            [
                tmp.path().join("package-lock.json"),
                tmp.path().join("cache/npm/lit@3.3.1/package.json")
            ]
        );
        Ok(())
    }

    #[test]
    fn a_cached_package_with_another_integrity_has_no_entry_file() -> TestResult {
        let tmp = library(&integrity(b"evil"))?;
        let map = imports(tmp.path()).with_library(&serde_json::json!({}), [].into_iter()).json();
        assert_eq!(map, r#"{"imports":{"lit/":"/vendor/lit@3.3.1/"}}"#);
        Ok(())
    }
}
