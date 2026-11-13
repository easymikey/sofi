//! Reading the inputs of a run: the manifest, the package.json next to it,
//! the lock and the declaration files its types come from.
use std::path::{Path, PathBuf};

use crate::{
    Diagnostic, Error, ImportBase,
    manifest::cem::Manifest,
    manifest::declarations::{self, Declarations},
    packages::{
        cache_root,
        exports::{self, Library, Packages, Scope, dir_or_here},
        is_verified, package_dir,
    },
    plan::import_map::Imports,
};

/// What [`Elements::generate`](crate::Elements::generate) reads.
pub(crate) struct Inputs {
    pub(crate) manifest: String,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PackageJson>,
    /// The `.d.ts` files the manifest's types come from; none when the
    /// manifest is malformed, which generation reports.
    pub(crate) declarations: Option<Declarations>,
    /// Locked packages the cache lacks, reported once generation ran.
    pub(crate) missing: Vec<Diagnostic>,
}

/// A package.json that was read, parsed once.
pub(crate) struct PackageJson {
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
    let cache = packages.cache.map(Path::to_path_buf).or_else(cache_root);
    let text = std::fs::read_to_string(manifest)
        .map_err(|source| Error::Read { path: manifest.to_path_buf(), source })?;
    let shown = manifest.parent().map_or_else(PathBuf::new, Path::to_path_buf);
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
    let lock = packages.pins.map(|pins| Lock { path: None, value: pins.clone() }).or_else(|| {
        nearest_lock([package.as_path(), dir.as_path()].into_iter().flat_map(Path::ancestors))
    });
    let package_json = owning.map(|(path, value)| PackageJson {
        path,
        value,
        imports: lock_imports(lock.as_ref(), base, cache.as_deref()),
    });
    let library_root = package_json.as_ref().and_then(|found| absolute(found.path.parent()?).ok());
    let library = package_json
        .as_ref()
        .zip(library_root.as_deref())
        .and_then(|(found, root)| Some(Library { root, package_json: found.value.as_ref().ok()? }));
    let scope =
        Scope { library, lock: lock.as_ref().map(|lock| &lock.value), cache: cache.as_deref() };
    let (declarations, missing) = serde_json::from_str(&text)
        .ok()
        .map(|parsed: Manifest| {
            exports::declarations(&package, &dir, declarations::entries(&package, &parsed), &scope)
        })
        .unzip();
    Ok(Inputs { declarations, manifest: text, package_json, missing: missing.unwrap_or_default() })
}

/// A package-lock.json, or the pins that stand in for one, which have no path.
struct Lock {
    path: Option<PathBuf>,
    value: serde_json::Value,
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
fn lock_imports(lock: Option<&Lock>, base: &ImportBase, cache: Option<&Path>) -> Imports {
    lock.map_or_else(
        || Imports { base: base.clone(), ..Imports::default() },
        |Lock { path, value }| {
            let imports = Imports::of_lock(
                value,
                |name, version| cached(value, cache?, (name, version)),
                base.clone(),
            );
            Imports {
                read_files: path.iter().cloned().chain(imports.read_files).collect(),
                ..imports
            }
        },
    )
}

/// The package-lock.json in the first of `dirs` where it reads and parses.
fn nearest_lock<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> Option<Lock> {
    dirs.into_iter().map(|at| at.join("package-lock.json")).find_map(|path| {
        let value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
        Some(Lock { path: Some(path), value })
    })
}

/// The path and the document of the package.json of `name` at `version` in
/// the cache `root`, when the cached package holds the integrity `lock` names.
fn cached(
    lock: &serde_json::Value,
    root: &Path,
    (name, version): (&str, &str),
) -> Option<(PathBuf, serde_json::Value)> {
    let entry = lock.get("packages")?.get(format!("node_modules/{name}").as_str())?;
    // An entry without integrity (a link) has nothing to check the cache against.
    let integrity = entry.get("integrity").and_then(serde_json::Value::as_str);
    let path = package_dir(root, name, version)
        .filter(|dir| integrity.is_none_or(|integrity| is_verified(dir, integrity)))?
        .join("package.json");
    let value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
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

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A library in a temporary directory whose lock names lit 3.3.1 with
    /// `sha512-real`, and a cache where lit holds `held`.
    fn library(held: &str) -> std::io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        std::fs::write(
            tmp.path().join("package-lock.json"),
            r#"{ "packages": { "node_modules/lit": { "version": "3.3.1", "integrity": "sha512-real" } } }"#,
        )?;
        let lit = tmp.path().join("cache/npm/lit@3.3.1");
        std::fs::create_dir_all(&lit)?;
        std::fs::write(lit.join("package.json"), r#"{ "main": "index.js" }"#)?;
        std::fs::write(lit.join(crate::INTEGRITY_FILE), held)?;
        Ok(tmp)
    }

    fn imports(dir: &Path) -> Imports {
        let cache = dir.join("cache");
        lock_imports(nearest_lock(dir.ancestors()).as_ref(), &ImportBase::default(), Some(&cache))
    }

    #[test]
    fn the_map_names_the_lock_and_the_cached_package_json_it_read() -> TestResult {
        let tmp = library("sha512-real")?;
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
        let tmp = library("sha512-evil")?;
        let map = imports(tmp.path()).with_library(&serde_json::json!({}), [].into_iter()).json();
        assert_eq!(map, r#"{"imports":{"lit/":"/vendor/lit@3.3.1/"}}"#);
        Ok(())
    }
}
