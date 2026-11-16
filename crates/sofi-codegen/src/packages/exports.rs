//! Resolving specifiers to declaration files: package.json `exports`, the
//! lock, the package cache and the boundary files may be read from.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use super::{Cache, Lock, Pin};
use crate::{
    Diagnostic,
    manifest::declarations::{self, DeclarationFile, Declarations, Resolution, Uncached},
};

/// `entries` and every file they import, transitively, resolved in `scope`. A
/// file that cannot be read, or is outside the [`Boundary`] of `root` and
/// `manifest_dir`, declares nothing. The diagnostics name the locked packages
/// a specifier led to that the cache lacks.
pub(crate) fn declarations(
    root: &Path,
    manifest_dir: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
    scope: &Scope<'_>,
) -> (Declarations, Vec<Diagnostic>) {
    let cache = scope.cache;
    let boundary = Boundary::new(root, manifest_dir, cache);
    let known = closure(scope, &boundary, BTreeMap::new(), entries.into_iter().collect());
    let missing: BTreeSet<Uncached> =
        known.values().flatten().flat_map(DeclarationFile::missing).cloned().collect();
    let declarations = Declarations::new(
        root.to_path_buf(),
        known
            .into_iter()
            .filter_map(|(file, module)| module.map(|module| (file, module)))
            .collect(),
        cache.and_then(|cache| std::fs::canonicalize(cache.npm()).ok()),
        std::fs::canonicalize(root).ok(),
    );
    let missing = missing
        .into_iter()
        .map(|Uncached { name, version }| Diagnostic::MissingDependency { name, version })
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
    let from = file.parent()?;
    Some(declarations::parse(&source, |specifier| resolve(from, specifier, scope)))
}

/// The first of [`candidates`] that is a file, else the first of those of the
/// package `specifier` names in the cache, at the version the lock names: the
/// only other place a bare specifier leads.
fn resolve(from: &Path, specifier: &str, scope: &Scope<'_>) -> Resolution {
    let own = candidates(from, specifier, scope.library.as_ref());
    if !own.is_empty() {
        return first_file(own);
    }
    let (name, _) = split_bare(specifier);
    match scope.locked(name) {
        Some(Ok(root)) => first_file(cached_candidates(from, specifier, &root)),
        Some(Err(uncached)) => Resolution::NotCached(uncached),
        None => Resolution::Nowhere,
    }
}

/// [`candidates`] of `specifier` against the cached package at `root`.
fn cached_candidates(from: &Path, specifier: &str, root: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .map_or_else(Vec::new, |package_json| {
            candidates(from, specifier, Some(&Library { root, package_json: &package_json }))
        })
}

/// The first of `candidates` that is a file, with symlinks followed.
fn first_file(candidates: Vec<PathBuf>) -> Resolution {
    candidates
        .into_iter()
        .find_map(|path| std::fs::canonicalize(path).ok().filter(|real| real.is_file()))
        .map_or(Resolution::Nowhere, Resolution::Found)
}

/// The library being read: its directory and its package.json.
pub(crate) struct Library<'a> {
    pub(crate) root: &'a Path,
    pub(crate) package_json: &'a serde_json::Value,
}

/// What a bare specifier resolves against: the library and its lock file.
pub(crate) struct Scope<'a> {
    pub(crate) library: Option<Library<'a>>,
    /// The package-lock.json or the pins that stand in for it.
    pub(crate) lock: Option<&'a Lock<'a>>,
    /// The cache; none when there is no home to put one in.
    pub(crate) cache: Option<&'a Cache>,
}

impl Scope<'_> {
    /// The cache directory of the version the lock names for `name`, or that
    /// version when the cache lacks it; `None` when the lock names none.
    fn locked(&self, name: &str) -> Option<Result<PathBuf, Uncached>> {
        let (version, integrity) = self.lock?.locked(name)?;
        let dir = self
            .cache
            .and_then(|cache| cache.package(name, version))
            .filter(|dir| dir.path().join("package.json").is_file())
            // An entry without integrity (a link) has nothing to check the cache against.
            .filter(|dir| integrity.is_none_or(|integrity| dir.verified(integrity)))
            .map(|dir| dir.path().to_path_buf());
        Some(dir.ok_or_else(|| Uncached { name: name.to_owned(), version: version.to_owned() }))
    }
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

/// The conditions a browser matches in `exports`.
pub(crate) const BROWSER: &[&str] = &["browser", "import", "default"];

/// The subpath (`./sub`) under which `exports` exposes the package file
/// `file` (`./dir/file.js`): the first key whose target, picked as
/// [`export_target`] picks it, is `file` or a pattern matching it.
pub(crate) fn reverse_export(
    exports: &serde_json::Value,
    file: &str,
    conditions: &[&str],
) -> Option<String> {
    exports.as_object()?.iter().find_map(|(key, target)| {
        match condition_target(target, None, conditions)? {
            Resolved::Path(target) => subpath_of(key, &target, file),
            Resolved::Null => None,
        }
    })
}

/// The `exports` key `key` with its `*` filled when its `target` matches
/// `file`.
fn subpath_of(key: &str, target: &str, file: &str) -> Option<String> {
    match target.split_once('*') {
        None => (target == file).then(|| key.to_owned()),
        Some((before, after)) => {
            let star = file.strip_prefix(before)?.strip_suffix(after)?;
            Some(key.replacen('*', star, 1))
        }
    }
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

/// The file in the package `dir` that a package.json field such as
/// `customElements` names, with or without a leading `./`; none when the
/// field would lead outside the package.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// let dir = Path::new("/c/npm/kit@1.0.0");
/// assert_eq!(
///     sofi_codegen::package_file(dir, "./dist/cem.json"),
///     Some(dir.join("dist/cem.json"))
/// );
/// assert_eq!(sofi_codegen::package_file(dir, "/etc/hosts"), None);
/// assert_eq!(sofi_codegen::package_file(dir, "../other@1/cem.json"), None);
/// ```
#[doc(hidden)]
#[must_use]
pub fn package_file(dir: &Path, field: &str) -> Option<PathBuf> {
    let rest = field.strip_prefix("./").unwrap_or(field);
    // `is_package_target` lets an empty segment through, so `/etc` would join as a root.
    let relative =
        Path::new(rest).components().all(|part| matches!(part, std::path::Component::Normal(_)));
    (relative && is_package_target(&format!("./{rest}"))).then(|| dir.join(rest))
}

/// Whether `path` starts with `./` and has no segment after it that decodes
/// to `.`, `..` or `node_modules`, or that hides a separator as `%2F` or
/// `%5C`, so it stays inside the package, as in Node's resolver.
fn is_package_target(path: &str) -> bool {
    path.strip_prefix("./").is_some_and(|rest| rest.split(['/', '\\']).all(is_inner_segment))
}

/// Whether the path `segment`, once percent-decoded, is not `.`, `..` or
/// `node_modules` (any case) and holds no `/` or `\`.
fn is_inner_segment(segment: &str) -> bool {
    let decoded = percent_decoded(segment).to_ascii_lowercase();
    !decoded.contains(['/', '\\']) && !matches!(decoded.as_str(), "." | ".." | "node_modules")
}

/// `text` with each `%XX` replaced by the byte it names, once; a malformed
/// escape stays as written.
fn percent_decoded(text: &str) -> String {
    text.split('%')
        .enumerate()
        .map(|(at, part)| match (at, escape(part)) {
            (0, _) => part.to_owned(),
            (_, Some((byte, rest))) => format!("{}{rest}", char::from(byte)),
            (_, None) => format!("%{part}"),
        })
        .collect()
}

/// The byte the two hex digits that start `part` name, and what follows them.
fn escape(part: &str) -> Option<(u8, &str)> {
    let (hex, rest) = part.split_at_checked(2)?;
    let all_hex = hex.bytes().all(|b| b.is_ascii_hexdigit());
    all_hex.then(|| u8::from_str_radix(hex, 16).ok()).flatten().map(|byte| (byte, rest))
}

/// Where the packages of the library's tree come from: the [`Cache`] and
/// the pins that stand in for the package-lock.json.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Packages<'a> {
    pub(crate) cache: Option<&'a Cache>,
    pub(crate) pins: Option<&'a [Pin]>,
}

/// `dir`, or the current directory for the empty path.
pub(crate) fn dir_or_here(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() { Path::new(".") } else { dir }
}

/// The directories `.d.ts` files may be read from, canonical: the types
/// directory, the manifest directory and the package cache.
struct Boundary(Vec<PathBuf>);

impl Boundary {
    fn new(types: &Path, manifest_dir: &Path, cache: Option<&Cache>) -> Self {
        let dir = dir_or_here(manifest_dir);
        Self(
            [types.to_path_buf(), dir.to_path_buf()]
                .into_iter()
                .filter_map(|root| std::fs::canonicalize(root).ok())
                .chain(cache.and_then(|cache| std::fs::canonicalize(cache.npm()).ok()))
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

/// Whether the package in `dir` with `package_json` has no JavaScript for a
/// browser: no `exports` target other than a declaration, no `module` or
/// `main`, and no `index.js`.
pub(crate) fn type_only(dir: &Path, package_json: &serde_json::Value) -> bool {
    let runtime = |field: &str| package_json.get(field).is_some_and(runtime_target);
    !(runtime("exports") || runtime("module") || runtime("main") || dir.join("index.js").is_file())
}

/// Whether `target` (an `exports` value or a `module`/`main` string) names
/// anything but a declaration file.
fn runtime_target(target: &serde_json::Value) -> bool {
    use serde_json::Value;
    match target {
        Value::String(file) => !file.is_empty() && !file.contains(".d."),
        Value::Array(targets) => targets.iter().any(runtime_target),
        Value::Object(map) => map.values().any(runtime_target),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Whether the cached package in `dir` has no JavaScript a browser could
/// load, so `sofi vendor` leaves it out; one without a readable package.json
/// is not.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = std::env::temp_dir().join("sofi-type-only-doc");
/// std::fs::create_dir_all(&dir)?;
/// std::fs::write(dir.join("package.json"), r#"{"types": "index.d.ts"}"#)?;
/// assert!(sofi_codegen::is_type_only(&dir));
/// # std::fs::remove_dir_all(&dir)?;
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn is_type_only(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .is_some_and(|json| type_only(dir, &json))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::integrity;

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
    fn only_files_under_a_root_are_within() {
        let roots = [PathBuf::from("/a")];
        assert!(within(&roots, Path::new("/a/b/x.d.ts")));
        assert!(!within(&roots, Path::new("/ab/x.d.ts")));
        assert!(!within(&roots, Path::new("/x.d.ts")));
    }

    #[test]
    fn a_cached_package_counts_only_with_the_integrity_the_lock_names() -> std::io::Result<()> {
        // given lit in the cache, installed by a lock with another integrity
        let tmp = tempfile::tempdir()?;
        let cache = Cache::new(tmp.path());
        let dir = cache.package("lit", "3.3.1").ok_or_else(|| std::io::Error::other("name"))?;
        let package_json = |into: &Path| std::fs::write(into.join("package.json"), "{}");
        let real = integrity(b"lit 3.3.1");
        dir.install(&integrity(b"evil"), package_json)?;
        let lit = serde_json::json!({ "version": "3.3.1", "integrity": real });
        let value = serde_json::json!({ "packages": { "node_modules/lit": lit } });
        let lock = Lock::File { path: PathBuf::from("package-lock.json"), value };
        let scope = Scope { library: None, lock: Some(&lock), cache: Some(&cache) };

        // then it is missing, until it holds the lock's integrity
        let uncached = Uncached { name: "lit".to_owned(), version: "3.3.1".to_owned() };
        assert_eq!(scope.locked("lit"), Some(Err(uncached)));
        dir.install(&real, package_json)?;
        assert_eq!(scope.locked("lit"), Some(Ok(dir.path().to_path_buf())));
        Ok(())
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
    fn exports_conditions_resolve_by_key_order_not_by_condition_order() {
        // `import` comes before `browser` in the file, after it in BROWSER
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
        assert_eq!(
            paths(&from_library("kit", &package_json)).first().copied(),
            Some("/lib/d.d.ts")
        );
    }

    #[test]
    fn a_percent_encoded_node_modules_segment_is_not_a_package_target() {
        assert!(!is_package_target("./%6Eode_modules/x.js"));
    }

    #[test]
    fn a_percent_encoded_parent_segment_is_not_a_package_target() {
        assert!(!is_package_target("./%2E%2E/x.js"));
    }

    #[test]
    fn a_lowercase_percent_encoded_dot_is_not_a_package_target() {
        assert!(!is_package_target("./%2e/x.js"));
    }

    #[test]
    fn a_mixed_case_percent_encoded_node_modules_is_not_a_package_target() {
        assert!(!is_package_target("./Node%5Fmodules/x.js"));
    }

    #[test]
    fn an_encoded_slash_is_not_a_package_target() {
        assert!(!is_package_target("./a%2Fb.js"));
    }

    #[test]
    fn an_encoded_backslash_is_not_a_package_target() {
        assert!(!is_package_target("./a%5cb.js"));
    }

    #[test]
    fn an_ordinary_or_malformed_percent_segment_is_a_package_target() {
        assert!(is_package_target("./a%20b/%zz%2.js"));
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
