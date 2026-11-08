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
    let dir = manifest
        .parent()
        .map_or_else(PathBuf::new, Path::to_path_buf);
    let package_json_path = dir.join("package.json");
    let package_json = std::fs::read_to_string(&package_json_path)
        .ok()
        .map(|raw| PackageJson::parse(package_json_path, &raw));
    let package =
        types.map_or_else(|| types_dir(package_json.as_ref(), &dir), Path::to_path_buf);
    Ok(Inputs {
        declarations: serde_json::from_str(&text)
            .ok()
            .map(|parsed: Manifest| load_in(&package, &dir, &parsed)),
        manifest: text,
        package_json,
    })
}

/// The `.d.ts` files under `root` that the types of `manifest` come from, with
/// the manifest located at `manifest_dir`.
fn load_in(root: &Path, manifest_dir: &Path, manifest: &Manifest) -> Declarations {
    declarations(root, manifest_dir, named::entries(root, manifest))
}

/// `entries` and every file they import, transitively. A file that cannot be
/// read, or is outside the [`Boundary`] of `root` and `manifest_dir`,
/// declares nothing.
pub(crate) fn declarations(
    root: &Path,
    manifest_dir: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
) -> Declarations {
    let resolver = resolver();
    let boundary = Boundary::new(root, manifest_dir);
    let known = closure(
        &resolver,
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
    resolver: &oxc_resolver::Resolver,
    boundary: &Boundary,
    known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> Loaded {
    let done = std::iter::repeat(()).try_fold((known, frontier), |state, ()| {
        round(resolver, boundary, state.0, state.1)
    });
    match done {
        ControlFlow::Break(all) | ControlFlow::Continue((all, _)) => all,
    }
}

/// One round of [`closure`]: breaks with the result once `frontier` is empty,
/// else continues with the files the round links to. Iterative, so a long
/// chain of imports cannot overflow the stack.
fn round(
    resolver: &oxc_resolver::Resolver,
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
            let module = read_module(resolver, boundary, &file);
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
    resolver: &oxc_resolver::Resolver,
    boundary: &Boundary,
    file: &Path,
) -> Option<Module> {
    let source = std::fs::read_to_string(boundary.real(file)?).ok()?;
    Some(named::parse(&source, |specifier| {
        resolver
            .resolve(file.parent()?, specifier)
            .ok()
            .map(oxc_resolver::Resolution::into_path_buf)
    }))
}

/// Resolves `.d.ts` specifiers the way TypeScript does for types.
fn resolver() -> oxc_resolver::Resolver {
    let ts = || vec![".d.ts".to_owned(), ".ts".to_owned()];
    oxc_resolver::Resolver::new(oxc_resolver::ResolveOptions {
        extensions: ts(),
        extension_alias: vec![(".js".to_owned(), ts())],
        condition_names: vec!["types".to_owned(), "import".to_owned()],
        main_fields: vec!["types".to_owned(), "typings".to_owned()],
        ..oxc_resolver::ResolveOptions::default()
    })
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

/// Whether `file` is named `*.ts`, `*.d.mts` or `*.d.cts`: the resolver can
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
}
