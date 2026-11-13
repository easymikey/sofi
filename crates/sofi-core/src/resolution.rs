//! Resolving specifiers to declaration files: package.json `exports`, the
//! lock, the package cache and the boundary files may be read from.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use crate::{
    Diagnostic,
    declarations::{self, DeclarationFile, Declarations},
};

/// `entries` and every file they import, transitively, resolved through the
/// package.json at or above `manifest_dir`. A file that cannot be read, or is
/// outside the [`Boundary`] of `root` and `manifest_dir`, declares nothing.
/// Packages come from the `cache`; the diagnostics name the locked packages a
/// specifier led to that the cache lacks. `pins`, when given, stand in for the
/// package-lock.json.
pub(crate) fn declarations(
    root: &Path,
    manifest_dir: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
    cache: Option<&Path>,
    pins: Option<&serde_json::Value>,
) -> (Declarations, Vec<Diagnostic>) {
    // The library's package.json is the nearest one above the manifest, as
    // Node finds a package's own name.
    let found = manifest_dir.ancestors().find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
        Some((dir, serde_json::from_str(&text).ok()?))
    });
    // The lock is the nearest package-lock.json above the types, else above
    // the manifest.
    let lock = pins.cloned().or_else(|| {
        [root, manifest_dir].into_iter().flat_map(Path::ancestors).find_map(|dir| {
            let text = std::fs::read_to_string(dir.join("package-lock.json")).ok()?;
            serde_json::from_str(&text).ok()
        })
    });
    let scope = Scope {
        library: found.as_ref().map(|(dir, package_json)| Library { root: dir, package_json }),
        lock,
        cache,
        missing: RefCell::default(),
    };
    let boundary = Boundary::new(root, manifest_dir, cache);
    let known = closure(&scope, &boundary, BTreeMap::new(), entries.into_iter().collect());
    let declarations = Declarations::new(
        root.to_path_buf(),
        known
            .into_iter()
            .filter_map(|(file, module)| module.map(|module| (file, module)))
            .collect(),
        cache.and_then(|at| std::fs::canonicalize(at.join("npm")).ok()),
        std::fs::canonicalize(root).ok(),
    );
    let missing = scope
        .missing
        .into_inner()
        .into_iter()
        .map(|(name, version)| Diagnostic::MissingDependency { name, version })
        .collect();
    (declarations, missing)
}

/// Modules by file; `None` for a file that could not be read.
type Loaded = BTreeMap<PathBuf, Option<DeclarationFile>>;

/// `known` and the modules of `frontier` and, round by round, of the files
/// they link to. `None` marks a file that was tried and could not be read.
fn closure(
    scope: &Scope<'_>,
    boundary: &Boundary,
    known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> Loaded {
    let done = std::iter::repeat(())
        .try_fold((known, frontier), |state, ()| round(scope, boundary, state.0, state.1));
    match done {
        ControlFlow::Break(all) | ControlFlow::Continue((all, _)) => all,
    }
}

/// One round of [`closure`]: breaks with the result once `frontier` is empty,
/// else continues with the files the round links to. Iterative, so a long
/// chain of imports cannot overflow the stack.
fn round(
    scope: &Scope<'_>,
    boundary: &Boundary,
    known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> ControlFlow<Loaded, (Loaded, BTreeSet<PathBuf>)> {
    if frontier.is_empty() {
        return ControlFlow::Break(known);
    }
    let round: Vec<(PathBuf, Option<DeclarationFile>)> = frontier
        .into_iter()
        .map(|file| {
            let module = read_module(scope, boundary, &file);
            (file, module)
        })
        .collect();
    let links: BTreeSet<PathBuf> = round
        .iter()
        .filter_map(|(_, module)| module.as_ref())
        .flat_map(DeclarationFile::links)
        .cloned()
        .collect();
    let known: Loaded = known.into_iter().chain(round).collect();
    let next = links.into_iter().filter(|file| !known.contains_key(file)).collect();
    ControlFlow::Continue((known, next))
}

/// The names `file` declares, with its specifiers resolved. The one place a
/// `.d.ts` is read: a file outside the `boundary` is not.
fn read_module(scope: &Scope<'_>, boundary: &Boundary, file: &Path) -> Option<DeclarationFile> {
    let source = std::fs::read_to_string(boundary.real(file)?).ok()?;
    Some(declarations::parse(&source, |specifier| {
        resolved_candidates(file.parent()?, specifier, scope)
            .into_iter()
            .find_map(|path| std::fs::canonicalize(path).ok().filter(|real| real.is_file()))
    }))
}

/// [`candidates`], else those of the package `specifier` names in the cache,
/// at the version the lock names: the only other place a bare specifier leads.
fn resolved_candidates(from: &Path, specifier: &str, scope: &Scope<'_>) -> Vec<PathBuf> {
    let own = candidates(from, specifier, scope.library.as_ref());
    if !own.is_empty() {
        return own;
    }
    let (name, _) = split_bare(specifier);
    scope
        .locked(name)
        .and_then(|root| {
            let text = std::fs::read_to_string(root.join("package.json")).ok()?;
            Some((root, serde_json::from_str(&text).ok()?))
        })
        .map_or_else(Vec::new, |(root, package_json)| {
            candidates(from, specifier, Some(&Library { root: &root, package_json: &package_json }))
        })
}

/// The library being read: its directory and its package.json.
struct Library<'a> {
    root: &'a Path,
    package_json: &'a serde_json::Value,
}

/// What a bare specifier resolves against: the library and its lock file.
struct Scope<'a> {
    library: Option<Library<'a>>,
    /// The package-lock.json, parsed.
    lock: Option<serde_json::Value>,
    /// The cache root; none when there is no home to put one in.
    cache: Option<&'a Path>,
    /// The `(name, version)` of locked packages the cache lacks.
    missing: RefCell<BTreeSet<(String, String)>>,
}

impl Scope<'_> {
    /// The cache directory of the version the lock names for `name`.
    // shortcut: only the top-level `node_modules/<name>` entry counts, never a
    // nested one; upgrade when a library needs two versions of one package.
    fn locked(&self, name: &str) -> Option<PathBuf> {
        let version = self
            .lock
            .as_ref()?
            .get("packages")?
            .get(format!("node_modules/{name}").as_str())?
            .get("version")?
            .as_str()?;
        let dir = self.cache.and_then(|root| package_dir(root, name, version));
        if !dir.as_ref().is_some_and(|dir| dir.join("package.json").is_file()) {
            self.missing.borrow_mut().insert((name.to_owned(), version.to_owned()));
        }
        dir
    }
}

/// The root of sofi's cache: `$XDG_CACHE_HOME/sofi`, else `~/.cache/sofi`,
/// else `%LOCALAPPDATA%\sofi` where there is no home. Both the library and
/// the `sofi` binary use this rule; a caller that wants another directory
/// says so ([`Elements::cache`](crate::Elements::cache)).
///
/// # Examples
///
/// ```
/// let root = sofi_core::cache_root();
/// # let _ = root;
/// ```
#[doc(hidden)]
#[must_use]
pub fn cache_root() -> Option<PathBuf> {
    cache_root_from(|name| {
        std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
    })
}

/// [`cache_root`] with the environment given as a function.
fn cache_root_from(var: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    var("XDG_CACHE_HOME")
        .map(|dir| dir.join("sofi"))
        .or_else(|| var("HOME").map(|home| home.join(".cache").join("sofi")))
        .or_else(|| var("LOCALAPPDATA").map(|dir| dir.join("sofi")))
}

/// Where the cache under `root` keeps `name` at `version`; none when either
/// would leave the cache.
///
/// # Examples
///
/// ```
/// let dir = sofi_core::package_dir(std::path::Path::new("/c"), "lit", "3.3.1");
/// assert!(dir.is_some_and(|dir| dir.ends_with("lit@3.3.1")));
/// assert!(sofi_core::package_dir(std::path::Path::new("/c"), "../x", "1").is_none());
/// ```
#[doc(hidden)]
#[must_use]
pub fn package_dir(root: &Path, name: &str, version: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(format!("{name}@{version}"));
    dir.components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
        .then(|| root.join("npm").join(dir))
}

/// The files `specifier`, imported from a file in `from`, may lead to, best
/// first; the caller keeps the first that exists. Relative specifiers and the
/// library's own name resolve; any other bare specifier leads nowhere here.
fn candidates(from: &Path, specifier: &str, library: Option<&Library<'_>>) -> Vec<PathBuf> {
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
    [(".js", ".d.ts"), (".mjs", ".d.mts"), (".cjs", ".d.cts"), (".ts", ".d.ts")]
        .iter()
        .filter(|_| {
            !text.ends_with(".d.ts") && !text.ends_with(".d.mts") && !text.ends_with(".d.cts")
        })
        .find_map(|(from, to)| text.strip_suffix(from).map(|stem| format!("{stem}{to}")))
        .map(PathBuf::from)
        .into_iter()
        .chain(is_typescript(path).then(|| path.to_path_buf()))
        .chain([PathBuf::from(format!("{text}.d.ts")), path.join("index.d.ts")])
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
            let (name, rest) = specifier.split_at_checked(at).unwrap_or((specifier, ""));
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
        |exports| export_target(exports, &subpath, TYPES),
    );
    let fields = ["types", "typings"]
        .into_iter()
        .filter_map(|key| package_json.get(key)?.as_str().map(str::to_owned))
        .filter(|_| subpath == ".");
    exported
        .into_iter()
        .chain(fields)
        .flat_map(|target| file_candidates(&library.root.join(target.trim_start_matches("./"))))
        .collect()
}

/// The `exports` conditions that lead to declarations.
const TYPES: &[&str] = &["types", "import", "default"];

/// The path `exports` gives `subpath` (`.` or `./sub`); an object of
/// conditions gives its first key that is one of `conditions`.
pub(crate) fn export_target(
    exports: &serde_json::Value,
    subpath: &str,
    conditions: &[&str],
) -> Option<String> {
    let map = exports.as_object().filter(|map| map.keys().any(|key| key.starts_with('.')));
    map.map_or_else(
        || {
            (subpath == ".")
                .then_some(exports)
                .and_then(|whole| condition_target(whole, None, conditions))
        },
        // An exact key decides alone: Node does not try patterns after it.
        |map| {
            map.get(subpath).map_or_else(
                || pattern_target(map, subpath, conditions),
                |found| condition_target(found, None, conditions),
            )
        },
    )
    .and_then(|resolved| match resolved {
        Resolved::Path(path) => Some(path),
        Resolved::Null => None,
    })
}

/// The target of the `exports` key with one `*` that matches `subpath` with
/// the longest prefix, then the longest key.
fn pattern_target(
    map: &serde_json::Map<String, serde_json::Value>,
    subpath: &str,
    conditions: &[&str],
) -> Option<Resolved> {
    map.iter()
        .filter_map(|(key, target)| {
            let (prefix, suffix) = key.split_once('*')?;
            let captured = subpath.strip_prefix(prefix)?.strip_suffix(suffix)?;
            (!suffix.contains('*')).then_some(((prefix.len(), key.len()), captured, target))
        })
        .max_by_key(|(rank, ..)| *rank)
        .and_then(|(_, captured, target)| condition_target(target, Some(captured), conditions))
}

/// What a target of `exports` gives, when it gives anything.
enum Resolved {
    Path(String),
    /// `null`: nothing is exported and no sibling is tried.
    Null,
}

/// What `target` gives: nothing (`None`: the next sibling is tried), `null` or
/// a path. A string is a path when it is inside the package; an array gives
/// its first path and an empty one `null`; an object gives its first key that
/// is one of `conditions`. `captured` replaces each `*` of a pattern's target.
fn condition_target(
    target: &serde_json::Value,
    captured: Option<&str>,
    conditions: &[&str],
) -> Option<Resolved> {
    use serde_json::Value;
    match target {
        Value::String(path) => {
            let path = captured.map_or_else(|| path.clone(), |inner| path.replace('*', inner));
            is_package_target(&path).then_some(Resolved::Path(path))
        }
        Value::Array(targets) if targets.is_empty() => Some(Resolved::Null),
        Value::Array(targets) => targets.iter().find_map(|item| {
            condition_target(item, captured, conditions)
                .filter(|found| matches!(found, Resolved::Path(_)))
        }),
        Value::Object(object) => object
            .iter()
            .filter(|(name, _)| conditions.contains(&name.as_str()))
            .find_map(|(_, found)| condition_target(found, captured, conditions)),
        Value::Null => Some(Resolved::Null),
        Value::Bool(_) | Value::Number(_) => None,
    }
}

/// Whether `path` starts with `./` and has no `.`, `..` or `node_modules`
/// segment after it, so it stays inside the package.
// shortcut: percent-encoded `node_modules` is not caught, the canonical-path boundary still holds.
fn is_package_target(path: &str) -> bool {
    path.strip_prefix("./").is_some_and(|rest| {
        rest.split(['/', '\\']).all(|segment| {
            let segment = segment.to_ascii_lowercase().replace("%2e", ".");
            !matches!(segment.as_str(), "." | ".." | "node_modules")
        })
    })
}

/// `dir`, or the current directory for the empty path.
pub(crate) fn dir_or_here(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() { Path::new(".") } else { dir }
}

/// The directories `.d.ts` files may be read from, canonical: the types
/// directory, the manifest directory and the package cache.
struct Boundary(Vec<PathBuf>);

impl Boundary {
    fn new(types: &Path, manifest_dir: &Path, cache: Option<&Path>) -> Self {
        let dir = dir_or_here(manifest_dir);
        Self(
            [types.to_path_buf(), dir.to_path_buf()]
                .into_iter()
                .filter_map(|root| std::fs::canonicalize(root).ok())
                .chain(cache.and_then(|at| std::fs::canonicalize(at.join("npm")).ok()))
                .collect(),
        )
    }

    /// The canonical path of `file`, when it is a TypeScript file inside the
    /// boundary.
    fn real(&self, file: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(file).ok().filter(|real| is_typescript(real) && within(&self.0, real))
    }
}

/// Whether `file` is named `*.ts`, `*.d.mts` or `*.d.cts`: a specifier can
/// return any file a specifier names, such as `./.npmrc`.
fn is_typescript(file: &Path) -> bool {
    file.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| [".ts", ".d.mts", ".d.cts"].iter().any(|end| name.ends_with(end)))
}

/// Whether `file` is under one of `roots`.
fn within(roots: &[PathBuf], file: &Path) -> bool {
    roots.iter().any(|root| file.starts_with(root))
}

#[cfg(test)]
mod exports_cases;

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
    fn the_cache_root_follows_xdg_then_home_then_local_app_data() {
        let root = |vars: &'static [(&str, &str)]| {
            cache_root_from(|name| {
                vars.iter().find(|(key, _)| *key == name).map(|(_, value)| PathBuf::from(value))
            })
        };
        let all = &[("XDG_CACHE_HOME", "/x"), ("HOME", "/h"), ("LOCALAPPDATA", "/l")];
        assert_eq!(root(all), Some("/x/sofi".into()));
        assert_eq!(root(&all[1..]), Some("/h/.cache/sofi".into()));
        assert_eq!(root(&all[2..]), Some("/l/sofi".into()));
        assert_eq!(root(&[]), None);
    }

    #[test]
    fn a_package_lives_at_name_at_version_and_cannot_leave_the_cache() {
        let dir = |name, version| package_dir(Path::new("/c"), name, version);
        assert_eq!(dir("lit", "3.3.1"), Some("/c/npm/lit@3.3.1".into()));
        assert_eq!(dir("@a/b", "1.0.0"), Some("/c/npm/@a/b@1.0.0".into()));
        assert_eq!(dir("../x", "1"), None);
        assert_eq!(dir("a", "1/../../x"), None);
        assert_eq!(dir("/abs", "1"), None);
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
        let library = Library { root: Path::new("/lib"), package_json };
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
            paths(&candidates(Path::new("/a"), "../x.mjs", None)).first().copied(),
            Some("/a/../x.d.mts")
        );
        assert_eq!(
            paths(&candidates(Path::new("/a"), "./x.js", None)).first().copied(),
            Some("/a/./x.d.ts")
        );
    }

    #[test]
    fn a_bare_specifier_without_a_library_leads_nowhere() {
        assert_eq!(candidates(Path::new("/a"), "lit", None), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_dependency_of_the_library_leads_nowhere() {
        let package_json = serde_json::json!({"name": "kit"});
        assert_eq!(from_library("lit", &package_json), Vec::<PathBuf>::new());
        assert_eq!(from_library("kit-other", &package_json), Vec::<PathBuf>::new());
    }

    #[test]
    fn the_bare_name_resolves_through_the_first_exports_condition_it_accepts() {
        let package_json = serde_json::json!({
            "name": "kit",
            "types": "old.d.ts",
            "exports": {".": {"import": {"types": "./t.d.ts", "default": "./i.js"}, "default": "./d.js"}}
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
            paths(&from_library("@s/kit/ui/a.js", &package_json)).first().copied(),
            Some("/lib/ui/a.d.ts")
        );
        assert_eq!(
            paths(&from_library("@s/kit/x", &package_json)).first().copied(),
            Some("/lib/x.d.ts")
        );
        assert_eq!(
            paths(&from_library("@s/kit/y", &package_json)).first().copied(),
            Some("/lib/any/y.d.ts")
        );
    }

    #[test]
    fn a_subpath_without_exports_is_a_file_of_the_package() {
        let package_json = serde_json::json!({"name": "kit"});
        assert_eq!(
            paths(&from_library("kit/a.js", &package_json)).first().copied(),
            Some("/lib/a.d.ts")
        );
    }
}
