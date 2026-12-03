//! Resolving specifiers to declaration files: package.json `exports`, the
//! pins, the package cache and the boundary files may be read from.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use sofi_types::pin::Pins;

use super::Cache;
use crate::{
    Diagnostic, Error,
    manifest::declarations::{self, DeclarationFile, Declarations, Resolution, UncachedPackage},
};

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
    let cache = scope.cache;
    let boundary = Boundary::new(types_dir, manifest_dir, cache);
    let entries: BTreeSet<_> = entries.into_iter().collect();
    let entry_fallbacks: BTreeMap<_, _> = entries
        .iter()
        .filter(|file| {
            matches!(file.extension().and_then(|ext| ext.to_str()), Some("mts" | "cts"))
                && !file.is_file()
        })
        .map(|file| (file.clone(), file.with_extension("ts")))
        .collect();
    let frontier = entries
        .into_iter()
        .map(|file| entry_fallbacks.get(&file).cloned().unwrap_or(file))
        .collect();
    let files = collect_imports(scope, &boundary, BTreeMap::new(), frontier);
    let uncached_packages: BTreeSet<UncachedPackage> =
        files.values().flatten().flat_map(DeclarationFile::missing).cloned().collect();
    let declarations = Declarations::new(
        types_dir.to_path_buf(),
        files.into_iter().filter_map(|(file, module)| Some((file, module?))).collect(),
        cache.and_then(|cache| std::fs::canonicalize(cache.npm()).ok()),
        std::fs::canonicalize(types_dir).ok(),
    )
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

/// `files` and the modules of `frontier` and, round by round, of the files
/// they link to. `None` marks a file that was tried and could not be read.
fn collect_imports(
    scope: &DeclarationSources<'_>,
    boundary: &Boundary,
    files: DeclarationFiles,
    frontier: BTreeSet<PathBuf>,
) -> DeclarationFiles {
    let done = std::iter::repeat(())
        .try_fold((files, frontier), |state, ()| read_frontier(scope, boundary, state.0, state.1));
    match done {
        ControlFlow::Break(all) | ControlFlow::Continue((all, _)) => all,
    }
}

/// One round of [`collect_imports`]: breaks with the result once `frontier` is empty,
/// else continues with the files the round links to. Iterative, so a long
/// chain of imports cannot overflow the stack.
fn read_frontier(
    scope: &DeclarationSources<'_>,
    boundary: &Boundary,
    files: DeclarationFiles,
    frontier: BTreeSet<PathBuf>,
) -> ControlFlow<DeclarationFiles, (DeclarationFiles, BTreeSet<PathBuf>)> {
    if frontier.is_empty() {
        return ControlFlow::Break(files);
    }
    let modules: Vec<(PathBuf, Option<DeclarationFile>)> = frontier
        .into_iter()
        .map(|file| {
            let module = read_module(scope, boundary, &file);
            (file, module)
        })
        .collect();
    let links: BTreeSet<PathBuf> = modules
        .iter()
        .filter_map(|(_, module)| module.as_ref())
        .flat_map(DeclarationFile::links)
        .cloned()
        .collect();
    let files: DeclarationFiles = files.into_iter().chain(modules).collect();
    let next = links.into_iter().filter(|file| !files.contains_key(file)).collect();
    ControlFlow::Continue((files, next))
}

/// The names `file` declares, with its specifiers resolved. The one place a
/// `.d.ts` is read: a file outside the `boundary` is not.
fn read_module(
    scope: &DeclarationSources<'_>,
    boundary: &Boundary,
    file: &Path,
) -> Option<DeclarationFile> {
    let source = std::fs::read_to_string(boundary.real(file)?).ok()?;
    let from = file.parent()?;
    Some(declarations::parse(&source, |specifier| resolve(from, specifier, scope)))
}

/// The first of [`candidates`] that is a file, else the first of those of the
/// package `specifier` names in the cache, at the version pinned for it: the
/// only other place a bare specifier leads.
fn resolve(from: &Path, specifier: &str, scope: &DeclarationSources<'_>) -> Resolution {
    let own = candidates(from, specifier, scope.library.as_ref());
    if !own.is_empty() {
        return first_file(own);
    }
    let (name, _) = split_bare(specifier);
    match scope.pinned_package_dir(name) {
        Some(Ok(root)) => first_file(cached_candidates(from, specifier, &root)),
        Some(Err(uncached)) => Resolution::NotCached(uncached),
        None => Resolution::Nowhere(None),
    }
}

/// [`candidates`] of `specifier` against the cached package at `root`.
fn cached_candidates(from: &Path, specifier: &str, root: &Path) -> Vec<PathBuf> {
    crate::files::read::read_json(&root.join("package.json"))
        .map(|package_json| {
            candidates(from, specifier, Some(&Library { root, package_json: &package_json }))
        })
        .unwrap_or_default()
}

/// The first of `candidates` that is a file, with symlinks followed; else
/// nowhere, the best candidate being the one to watch.
fn first_file(candidates: Vec<PathBuf>) -> Resolution {
    let best = candidates.first().cloned();
    candidates
        .into_iter()
        .find_map(|path| std::fs::canonicalize(path).ok().filter(|real| real.is_file()))
        .map(Resolution::Found)
        .unwrap_or(Resolution::Nowhere(best))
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
    pub(crate) cache: Option<&'a Cache>,
}

impl DeclarationSources<'_> {
    /// The cache directory of the version pinned for `name`, or that version
    /// when the cache lacks it; `None` when `name` is not pinned.
    fn pinned_package_dir(&self, name: &str) -> Option<Result<PathBuf, UncachedPackage>> {
        let pin = self.pins?.get(name)?;
        let dir = self.cache.map(|cache| cache.package(&pin.integrity).path().to_path_buf());
        let cached_dir = dir.clone().filter(|dir| dir.join("package.json").is_file());
        Some(cached_dir.ok_or_else(|| UncachedPackage {
            name: name.to_owned(),
            version: pin.version.to_string(),
            dir,
        }))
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
        library.map(|library| bare_candidates(specifier, library)).unwrap_or_default()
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
    split
        .map(|at| {
            let (name, rest) = specifier.split_at_checked(at).unwrap_or((specifier, ""));
            (name, format!(".{rest}"))
        })
        .unwrap_or_else(|| (specifier, ".".to_owned()))
}

/// The files the library's `exports`, else its `types` and `typings`, give
/// `specifier`; none when it is not the library's name or `name/subpath`.
fn bare_candidates(specifier: &str, library: &Library<'_>) -> Vec<PathBuf> {
    let package_json = library.package_json;
    let (name, subpath) = split_bare(specifier);
    if package_json.get("name").and_then(serde_json::Value::as_str) != Some(name) {
        return Vec::new();
    }
    let exported = package_json
        .get("exports")
        .map(|exports| export_target(exports, &subpath, TYPES))
        // Without `exports`, a subpath is a file of the package.
        .unwrap_or_else(|| (subpath != ".").then(|| subpath.clone()));
    let fields = ["types", "typings"]
        .into_iter()
        .filter_map(|key| package_json.get(key)?.as_str())
        .map(str::to_owned)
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
    map.map(|map| {
        // An exact key decides alone: Node does not try patterns after it.
        map.get(subpath)
            .map(|found| condition_target(found, None, conditions))
            .unwrap_or_else(|| pattern_target(map, subpath, conditions))
    })
    .unwrap_or_else(|| {
        (subpath == ".")
            .then_some(exports)
            .and_then(|whole| condition_target(whole, None, conditions))
    })
    .and_then(|resolved| match resolved {
        ExportTarget::Path(path) => Some(path),
        ExportTarget::Null => None,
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
            ExportTarget::Path(target) => subpath_of(key, &target, file),
            ExportTarget::Null => None,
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
) -> Option<ExportTarget> {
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
enum ExportTarget {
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
) -> Option<ExportTarget> {
    use serde_json::Value;
    match target {
        Value::String(path) => {
            let path =
                captured.map(|inner| path.replace('*', inner)).unwrap_or_else(|| path.clone());
            is_package_target(&path).then_some(ExportTarget::Path(path))
        }
        Value::Array(targets) if targets.is_empty() => Some(ExportTarget::Null),
        Value::Array(targets) => targets.iter().find_map(|item| {
            condition_target(item, captured, conditions)
                .filter(|found| matches!(found, ExportTarget::Path(_)))
        }),
        Value::Object(object) => object
            .iter()
            .filter(|(name, _)| conditions.contains(&name.as_str()))
            .find_map(|(_, found)| condition_target(found, captured, conditions)),
        Value::Null => Some(ExportTarget::Null),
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
/// let dir = Path::new("/c/npm/sha512/010203");
/// assert_eq!(
///     sofi::__private::package_file(dir, "./dist/cem.json"),
///     Some(dir.join("dist/cem.json"))
/// );
/// assert_eq!(sofi::__private::package_file(dir, "/etc/hosts"), None);
/// assert_eq!(sofi::__private::package_file(dir, "../040506/cem.json"), None);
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
/// the pins given to [`Elements::pins`](crate::Elements::pins), else those
/// of `sofi.toml`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Packages<'a> {
    pub(crate) cache: Option<&'a Cache>,
    pub(crate) pins: Option<&'a Pins>,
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

/// The files under the package directory `dir`, as paths inside it; a
/// directory that cannot be read is an error naming it.
pub(crate) fn files_in(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    under(dir, dir)
}

/// The files under `dir`, as paths inside `root`.
fn under(root: &Path, dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let unread = |source| Error::Read { path: dir.to_path_buf(), source };
    let entries = std::fs::read_dir(dir).map_err(unread)?;
    let nested = entries
        .map(|entry| of_entry(root, &entry.map_err(unread)?, unread))
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(nested.concat())
}

/// The files of `entry`: itself, or what is under it when it is a directory;
/// `unread` says what an entry that cannot be told apart is.
fn of_entry(
    root: &Path,
    entry: &std::fs::DirEntry,
    unread: impl Fn(std::io::Error) -> Error,
) -> Result<Vec<PathBuf>, Error> {
    let path = entry.path();
    match entry.file_type().map_err(unread)? {
        kind if kind.is_dir() => under(root, &path),
        _ => Ok(path.strip_prefix(root).map(Path::to_path_buf).into_iter().collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::store_package;
    use crate::test_support::integrity;
    use rstest::rstest;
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

    #[test]
    fn a_cached_package_counts_only_under_the_integrity_the_lock_names() {
        // given lit in the cache under another integrity
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package_json = |into: &Path| std::fs::write(into.join("package.json"), "{}");
        let real = integrity(b"lit 3.3.1");
        store_package(&cache.package(&integrity(b"evil")), package_json).unwrap();
        let pin = Pin { version: "3.3.1".parse().unwrap(), integrity: real.clone() };
        let pins = Pins::from_iter([("lit".parse().unwrap(), pin)]);
        let scope = DeclarationSources { library: None, pins: Some(&pins), cache: Some(&cache) };

        // then it is missing, until it is under the lock's integrity
        let dir = cache.package(&real);
        let uncached = UncachedPackage {
            name: "lit".to_owned(),
            version: "3.3.1".to_owned(),
            dir: Some(dir.path().to_path_buf()),
        };
        assert_eq!(scope.pinned_package_dir("lit"), Some(Err(uncached)));
        store_package(&dir, package_json).unwrap();
        assert_eq!(scope.pinned_package_dir("lit"), Some(Ok(dir.path().to_path_buf())));
    }

    #[test]
    fn a_package_directory_that_cannot_be_listed_is_an_error_naming_it() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("gone");

        let error = files_in(&gone).unwrap_err();

        assert_eq!(error.to_string(), format!("cannot read {}", gone.display()));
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

    #[rstest]
    #[case::mjs("../x.mjs", "/a/../x.d.mts")]
    #[case::js("./x.js", "/a/./x.d.ts")]
    fn a_js_ending_maps_to_its_declaration_file(#[case] specifier: &str, #[case] first: &str) {
        assert_eq!(
            paths(&candidates(Path::new("/a"), specifier, None)).first().copied(),
            Some(first)
        );
    }

    #[test]
    fn a_bare_specifier_without_a_library_leads_nowhere() {
        assert_eq!(candidates(Path::new("/a"), "lit", None), Vec::<PathBuf>::new());
    }

    #[rstest]
    #[case::dependency("lit")]
    #[case::sibling_name("kit-other")]
    fn a_dependency_of_the_library_leads_nowhere(#[case] specifier: &str) {
        let package_json = serde_json::json!({"name": "kit"});
        assert_eq!(from_library(specifier, &package_json), Vec::<PathBuf>::new());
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

    #[rstest]
    #[case::pattern_with_suffix("@s/kit/ui/a.js", "/lib/ui/a.d.ts")]
    #[case::exact("@s/kit/x", "/lib/x.d.ts")]
    #[case::catch_all("@s/kit/y", "/lib/any/y.d.ts")]
    fn a_subpath_resolves_through_the_longest_exports_pattern(
        #[case] specifier: &str,
        #[case] first: &str,
    ) {
        let package_json = serde_json::json!({
            "name": "@s/kit",
            "exports": {
                "./*": "./any/*.d.ts",
                "./ui/*.js": {"types": "./ui/*.d.ts"},
                "./x": "./x.d.ts"
            }
        });
        assert_eq!(paths(&from_library(specifier, &package_json)).first().copied(), Some(first));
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

    #[test]
    fn a_subpath_without_exports_is_a_file_of_the_package() {
        let package_json = serde_json::json!({"name": "kit"});
        assert_eq!(
            paths(&from_library("kit/a.js", &package_json)).first().copied(),
            Some("/lib/a.d.ts")
        );
    }
}
