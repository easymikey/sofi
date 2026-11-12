//! The shell: every read and write of the files sofi touches. The pure core
//! gets text in and gives text out; see `plan.rs` for the effects this module
//! carries out.
#![expect(clippy::disallowed_methods, reason = "the imperative shell")]
use std::{
    collections::{BTreeSet, HashMap},
    io::ErrorKind,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use crate::{
    Effect,
    Error,
    manifest::Manifest,
    named::{self, Declarations, Module},
    plan::{OnDisk, Placed},
};

/// What [`Elements::generate`](crate::Elements::generate) reads.
pub(crate) struct Inputs {
    pub(crate) manifest: String,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PackageJson>,
    /// The `.d.ts` files the manifest's types come from; none when the
    /// manifest is malformed, which generation reports.
    pub(crate) declarations: Option<Declarations>,
}

/// A package.json that was read, parsed once.
pub(crate) struct PackageJson {
    pub(crate) path: PathBuf,
    /// The document, or what the JSON parser says about it.
    pub(crate) value: Result<serde_json::Value, String>,
}

impl PackageJson {
    pub(crate) fn parse(path: PathBuf, text: &str) -> Self {
        Self {
            path,
            value: serde_json::from_str(text).map_err(|problem| problem.to_string()),
        }
    }
}

/// The manifest, the package.json next to it (when readable) and the
/// directory of `.d.ts` files.
pub(crate) fn read(manifest: &Path, types: Option<&Path>) -> Result<Inputs, Error> {
    let text = std::fs::read_to_string(manifest).map_err(|source| Error::Read {
        path: manifest.to_path_buf(),
        source,
    })?;
    let shown = manifest
        .parent()
        .map_or_else(PathBuf::new, Path::to_path_buf);
    let package_json_path = shown.join("package.json");
    let package_json = std::fs::read_to_string(&package_json_path)
        .ok()
        .map(|raw| PackageJson::parse(package_json_path, &raw));
    // A leading `..` of a relative path is not a place on its own, so the paths
    // that reach it are absolute.
    let absolute = |path: &Path| {
        std::path::absolute(dir_or_here(path)).map_err(|source| Error::Read {
            path: path.to_path_buf(),
            source,
        })
    };
    let dir = absolute(&shown)?;
    let package =
        types.map_or_else(|| Ok(types_dir(package_json.as_ref(), &dir)), absolute)?;
    Ok(Inputs {
        declarations: serde_json::from_str(&text).ok().map(|parsed: Manifest| {
            declarations(&package, &dir, named::entries(&package, &parsed))
        }),
        manifest: text,
        package_json,
    })
}

/// `entries` and every file they import, transitively, resolved through the
/// package.json at or above `manifest_dir`. A file that cannot be read, or is
/// outside the [`Boundary`] of `root` and `manifest_dir`, declares nothing.
pub(crate) fn declarations(
    root: &Path,
    manifest_dir: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
) -> Declarations {
    // The library's package.json is the nearest one above the manifest, as
    // Node finds a package's own name.
    let found = manifest_dir.ancestors().find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
        Some((dir, serde_json::from_str(&text).ok()?))
    });
    let library = found.as_ref().map(|(dir, package_json)| Library {
        root: dir,
        package_json,
    });
    let boundary = Boundary::new(root, manifest_dir);
    let known = closure(
        library.as_ref(),
        &boundary,
        HashMap::new(),
        entries.into_iter().collect(),
    );
    Declarations::new(
        root.to_path_buf(),
        known
            .into_iter()
            .filter_map(|(file, module)| module.map(|module| (file, module)))
            .collect(),
    )
}

/// Modules by file; `None` for a file that could not be read.
type Loaded = HashMap<PathBuf, Option<Module>>;

/// `known` and the modules of `frontier` and, round by round, of the files
/// they link to. `None` marks a file that was tried and could not be read.
fn closure(
    library: Option<&Library<'_>>,
    boundary: &Boundary,
    known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> Loaded {
    let done = std::iter::repeat(()).try_fold((known, frontier), |state, ()| {
        round(library, boundary, state.0, state.1)
    });
    match done {
        ControlFlow::Break(all) | ControlFlow::Continue((all, _)) => all,
    }
}

/// One round of [`closure`]: breaks with the result once `frontier` is empty,
/// else continues with the files the round links to. Iterative, so a long
/// chain of imports cannot overflow the stack.
fn round(
    library: Option<&Library<'_>>,
    boundary: &Boundary,
    mut known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> ControlFlow<Loaded, (Loaded, BTreeSet<PathBuf>)> {
    if frontier.is_empty() {
        return ControlFlow::Break(known);
    }
    let round: Vec<(PathBuf, Option<Module>)> = frontier
        .into_iter()
        .map(|file| {
            let module = read_module(library, boundary, &file);
            (file, module)
        })
        .collect();
    let links: BTreeSet<PathBuf> = round
        .iter()
        .filter_map(|(_, module)| module.as_ref())
        .flat_map(Module::links)
        .cloned()
        .collect();
    known.extend(round);
    let next = links
        .into_iter()
        .filter(|file| !known.contains_key(file))
        .collect();
    ControlFlow::Continue((known, next))
}

/// The names `file` declares, with its specifiers resolved. The one place a
/// `.d.ts` is read: a file outside the `boundary` is not.
fn read_module(
    library: Option<&Library<'_>>,
    boundary: &Boundary,
    file: &Path,
) -> Option<Module> {
    let source = std::fs::read_to_string(boundary.real(file)?).ok()?;
    Some(named::parse(&source, |specifier| {
        resolved_candidates(file.parent()?, specifier, library)
            .into_iter()
            .find_map(|path| {
                std::fs::canonicalize(path)
                    .ok()
                    .filter(|real| real.is_file())
            })
    }))
}

/// [`candidates`], else those of the package `specifier` names in the nearest
/// `node_modules` above `from`: the only other place a bare specifier leads.
fn resolved_candidates(
    from: &Path,
    specifier: &str,
    library: Option<&Library<'_>>,
) -> Vec<PathBuf> {
    let own = candidates(from, specifier, library);
    if !own.is_empty() {
        return own;
    }
    let (name, _) = split_bare(specifier);
    from.ancestors()
        .find_map(|dir| {
            let root = dir.join("node_modules").join(name);
            let text = std::fs::read_to_string(root.join("package.json")).ok()?;
            Some((root, serde_json::from_str(&text).ok()?))
        })
        .map_or_else(Vec::new, |(root, package_json)| {
            candidates(
                from,
                specifier,
                Some(&Library {
                    root: &root,
                    package_json: &package_json,
                }),
            )
        })
}

/// The library being read: its directory and its package.json.
struct Library<'a> {
    root: &'a Path,
    package_json: &'a serde_json::Value,
}

/// The files `specifier`, imported from a file in `from`, may lead to, best
/// first; the caller keeps the first that exists. Relative specifiers and the
/// library's own name resolve; any other bare specifier leads nowhere here.
fn candidates(
    from: &Path,
    specifier: &str,
    library: Option<&Library<'_>>,
) -> Vec<PathBuf> {
    if [".", ".."].contains(&specifier)
        || specifier.starts_with("./")
        || specifier.starts_with("../")
    {
        file_candidates(&from.join(specifier))
    } else {
        library.map_or_else(Vec::new, |library| bare_candidates(specifier, library))
    }
}

/// `path` as a TypeScript file: the declaration file of a `.js`, `.mjs`,
/// `.cjs` or `.ts` ending, the file itself, `path.d.ts`, `path/index.d.ts`.
fn file_candidates(path: &Path) -> Vec<PathBuf> {
    // shortcut: a path that is not UTF-8 is compared lossily, so its ending is
    // never mapped; upgrade when a library ships such a path.
    let text = path.display().to_string();
    [
        (".js", ".d.ts"),
        (".mjs", ".d.mts"),
        (".cjs", ".d.cts"),
        (".ts", ".d.ts"),
    ]
    .iter()
    .filter(|_| {
        !text.ends_with(".d.ts")
            && !text.ends_with(".d.mts")
            && !text.ends_with(".d.cts")
    })
    .find_map(|(from, to)| text.strip_suffix(from).map(|stem| format!("{stem}{to}")))
    .map(PathBuf::from)
    .into_iter()
    .chain(is_typescript(path).then(|| path.to_path_buf()))
    .chain([
        PathBuf::from(format!("{text}.d.ts")),
        path.join("index.d.ts"),
    ])
    .collect()
}

/// The package name and the subpath (`.` or `./sub`) of a bare `specifier`.
fn split_bare(specifier: &str) -> (&str, String) {
    // A scoped name is `@scope/name`, so its subpath starts at the second `/`.
    let split = if specifier.starts_with('@') {
        specifier.match_indices('/').nth(1).map(|(at, _)| at)
    } else {
        specifier.find('/')
    };
    split.map_or_else(
        || (specifier, ".".to_owned()),
        |at| {
            let (name, rest) = specifier.split_at(at);
            (name, format!(".{rest}"))
        },
    )
}

/// The files the library's `exports`, else its `types` and `typings`, give
/// `specifier`; none when it is not the library's name or `name/subpath`.
fn bare_candidates(specifier: &str, library: &Library<'_>) -> Vec<PathBuf> {
    let package_json = library.package_json;
    let (name, subpath) = split_bare(specifier);
    if package_json.get("name").and_then(serde_json::Value::as_str) != Some(name) {
        return Vec::new();
    }
    let exported = package_json.get("exports").map_or_else(
        // Without `exports`, a subpath is a file of the package.
        || (subpath != ".").then(|| subpath.clone()),
        |exports| export_target(exports, &subpath),
    );
    let fields = ["types", "typings"]
        .into_iter()
        .filter_map(|key| package_json.get(key)?.as_str().map(str::to_owned))
        .filter(|_| subpath == ".");
    exported
        .into_iter()
        .chain(fields)
        .flat_map(|target| {
            file_candidates(&library.root.join(target.trim_start_matches("./")))
        })
        .collect()
}

/// The path `exports` gives `subpath` (`.` or `./sub`).
fn export_target(exports: &serde_json::Value, subpath: &str) -> Option<String> {
    let map = exports
        .as_object()
        .filter(|map| map.keys().any(|key| key.starts_with('.')));
    map.map_or_else(
        || {
            (subpath == ".")
                .then_some(exports)
                .and_then(|whole| condition_target(whole, ""))
        },
        |map| {
            map.get(subpath)
                .and_then(|found| condition_target(found, ""))
                .or_else(|| pattern_target(map, subpath))
        },
    )
}

/// The target of the `exports` key with a `*` that matches `subpath` with the
/// longest prefix.
fn pattern_target(
    map: &serde_json::Map<String, serde_json::Value>,
    subpath: &str,
) -> Option<String> {
    map.iter()
        .filter_map(|(key, target)| {
            let (prefix, suffix) = key.split_once('*')?;
            let captured = subpath.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((prefix.len(), captured, target))
        })
        .max_by_key(|(prefix, ..)| *prefix)
        .and_then(|(_, captured, target)| condition_target(target, captured))
}

/// The path in `target`, with `*` replaced by `captured`: a string, the first
/// of an array that gives one, or an object's `types`, `import` or `default`.
fn condition_target(target: &serde_json::Value, captured: &str) -> Option<String> {
    use serde_json::Value;
    match target {
        Value::String(path) => Some(path.replace('*', captured)),
        Value::Array(targets) => targets
            .iter()
            .find_map(|item| condition_target(item, captured)),
        Value::Object(conditions) => ["types", "import", "default"]
            .iter()
            .find_map(|name| condition_target(conditions.get(*name)?, captured)),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

/// The directory of the `.d.ts` entry point that package.json names, else
/// `dir`; also `dir` when the directory, with symlinks followed, is outside
/// `dir`.
fn types_dir(package_json: Option<&PackageJson>, dir: &Path) -> PathBuf {
    package_json
        .and_then(|package_json| package_json.value.as_ref().ok())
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

/// `dir`, or the current directory for the empty path.
fn dir_or_here(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }
}

/// The directories `.d.ts` files may be read from, canonical: the types
/// directory, the manifest directory and the `node_modules` of the manifest
/// directory and each of its ancestors (where Node finds a bare specifier).
struct Boundary(Vec<PathBuf>);

impl Boundary {
    fn new(types: &Path, manifest_dir: &Path) -> Self {
        let dir = dir_or_here(manifest_dir);
        // Dependencies resolve from the `node_modules` above the types and
        // above the manifest, as Node looks them up.
        let hoisted = [types, dir]
            .into_iter()
            .filter_map(|root| std::fs::canonicalize(root).ok())
            .flat_map(|real| ancestor_node_modules(&real).collect::<Vec<_>>());
        Self(
            [types.to_path_buf(), dir.to_path_buf()]
                .into_iter()
                .chain(hoisted)
                .filter_map(|root| std::fs::canonicalize(root).ok())
                .collect(),
        )
    }

    /// The canonical path of `file`, when it is a TypeScript file inside the
    /// boundary.
    fn real(&self, file: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(file)
            .ok()
            .filter(|real| is_typescript(real) && within(&self.0, real))
    }
}

/// Whether `file` is named `*.ts`, `*.d.mts` or `*.d.cts`: a specifier can
/// return any file a specifier names, such as `./.npmrc`.
fn is_typescript(file: &Path) -> bool {
    file.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| {
            [".ts", ".d.mts", ".d.cts"]
                .iter()
                .any(|end| name.ends_with(end))
        })
}

/// Whether `file` is under one of `roots`.
fn within(roots: &[PathBuf], file: &Path) -> bool {
    roots.iter().any(|root| file.starts_with(root))
}

/// `dir/node_modules`, `dir/../node_modules`, and so on up to the root.
fn ancestor_node_modules(dir: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    dir.ancestors()
        .map(|ancestor| ancestor.join("node_modules"))
}

/// What `root` holds at the files and module directories of `placed`: the
/// text of each file a placement writes that exists, and of every `.rs` file
/// in a module directory (empty for a file that is not text).
pub(crate) fn read_target(root: &Path, placed: &[Placed]) -> Result<OnDisk, Error> {
    let listed = placed
        .iter()
        .filter_map(|placed| placed.dir(root))
        .map(|dir| list_rs(&dir))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            (path, text)
        });
    let planned = placed
        .iter()
        .flat_map(|placed| placed.paths(root))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|path| read_existing(&path).map(|text| text.map(|text| (path, text))))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten();
    Ok(listed.chain(planned).collect())
}

/// The `.rs` files directly in `dir`; none when it does not exist.
fn list_rs(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>(),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(source),
    }
    .map(|paths| {
        paths
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect()
    })
    .map_err(|source| Error::Read {
        path: dir.to_path_buf(),
        source,
    })
}

/// Does what `effects` say: writes the files, creating directories, and
/// removes the stale ones.
pub(crate) fn apply(effects: &[Effect]) -> Result<(), Error> {
    effects.iter().try_for_each(|effect| match effect {
        Effect::Write { path, new, .. } => write_file(path, new),
        Effect::Remove { path, .. } => {
            std::fs::remove_file(path).map_err(|source| Error::Write {
                path: path.clone(),
                source,
            })
        }
        Effect::Input { .. }
        | Effect::Keep { .. }
        | Effect::Warn { .. }
        | Effect::Features { .. } => Ok(()),
    })
}

/// Creates the directory of `path` and writes `text` to it.
fn write_file(path: &Path, text: &str) -> Result<(), Error> {
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, text))
        .map_err(|source| Error::Write {
            path: path.to_path_buf(),
            source,
        })
}

/// The text of `path`, or `None` when it does not exist.
fn read_existing(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_typescript_files_are_read() {
        assert!(is_typescript(Path::new("/a/index.d.ts")));
        assert!(is_typescript(Path::new("/a/index.ts")));
        assert!(is_typescript(Path::new("/a/index.d.mts")));
        assert!(is_typescript(Path::new("/a/index.d.cts")));
        assert!(!is_typescript(Path::new("/a/.npmrc")));
        assert!(!is_typescript(Path::new("/a/index.js")));
        assert!(!is_typescript(Path::new("/a/ts")));
    }

    #[test]
    fn node_modules_of_every_ancestor_are_allowed() {
        assert_eq!(
            ancestor_node_modules(Path::new("/a/b")).collect::<Vec<_>>(),
            [
                PathBuf::from("/a/b/node_modules"),
                PathBuf::from("/a/node_modules"),
                PathBuf::from("/node_modules"),
            ]
        );
    }

    #[test]
    fn only_files_under_a_root_are_within() {
        let roots = [PathBuf::from("/a")];
        assert!(within(&roots, Path::new("/a/b/x.d.ts")));
        assert!(!within(&roots, Path::new("/ab/x.d.ts")));
        assert!(!within(&roots, Path::new("/x.d.ts")));
    }

    fn paths(found: &[PathBuf]) -> Vec<&str> {
        found.iter().filter_map(|path| path.to_str()).collect()
    }

    /// Candidates of `specifier` imported from `/lib/src`, for a library at
    /// `/lib` whose package.json is `package_json`.
    fn from_library(specifier: &str, package_json: &serde_json::Value) -> Vec<PathBuf> {
        let library = Library {
            root: Path::new("/lib"),
            package_json,
        };
        candidates(Path::new("/lib/src"), specifier, Some(&library))
    }

    #[test]
    fn a_relative_specifier_tries_the_file_then_its_declaration_then_its_index() {
        assert_eq!(
            paths(&candidates(Path::new("/a"), "./x", None)),
            ["/a/./x.d.ts", "/a/./x/index.d.ts"]
        );
    }

    #[test]
    fn a_js_ending_maps_to_its_declaration_file() {
        assert_eq!(
            paths(&candidates(Path::new("/a"), "../x.mjs", None))
                .first()
                .copied(),
            Some("/a/../x.d.mts")
        );
        assert_eq!(
            paths(&candidates(Path::new("/a"), "./x.js", None))
                .first()
                .copied(),
            Some("/a/./x.d.ts")
        );
    }

    #[test]
    fn a_bare_specifier_without_a_library_leads_nowhere() {
        assert_eq!(
            candidates(Path::new("/a"), "lit", None),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn a_dependency_of_the_library_leads_nowhere() {
        let package_json = serde_json::json!({"name": "kit"});
        assert_eq!(from_library("lit", &package_json), Vec::<PathBuf>::new());
        assert_eq!(
            from_library("kit-other", &package_json),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn the_bare_name_resolves_through_exports_conditions_in_order() {
        let package_json = serde_json::json!({
            "name": "kit",
            "types": "old.d.ts",
            "exports": {".": {"default": "./d.js", "import": {"default": "./i.js", "types": "./t.d.ts"}}}
        });
        let found = from_library("kit", &package_json);
        assert_eq!(paths(&found).first().copied(), Some("/lib/t.d.ts"));
        assert!(paths(&found).contains(&"/lib/old.d.ts"));
    }

    #[test]
    fn a_subpath_resolves_through_the_longest_exports_pattern() {
        let package_json = serde_json::json!({
            "name": "@s/kit",
            "exports": {
                "./*": "./any/*.d.ts",
                "./ui/*.js": {"types": "./ui/*.d.ts"},
                "./x": "./x.d.ts"
            }
        });
        assert_eq!(
            paths(&from_library("@s/kit/ui/a.js", &package_json))
                .first()
                .copied(),
            Some("/lib/ui/a.d.ts")
        );
        assert_eq!(
            paths(&from_library("@s/kit/x", &package_json))
                .first()
                .copied(),
            Some("/lib/x.d.ts")
        );
        assert_eq!(
            paths(&from_library("@s/kit/y", &package_json))
                .first()
                .copied(),
            Some("/lib/any/y.d.ts")
        );
    }

    #[test]
    fn a_subpath_without_exports_is_a_file_of_the_package() {
        let package_json = serde_json::json!({"name": "kit"});
        assert_eq!(
            paths(&from_library("kit/a.js", &package_json))
                .first()
                .copied(),
            Some("/lib/a.d.ts")
        );
    }
}
