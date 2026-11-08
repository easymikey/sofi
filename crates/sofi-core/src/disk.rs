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
            .map(|parsed: Manifest| load(&package, &parsed)),
        manifest: text,
        package_json,
    })
}

/// The `.d.ts` files under `root` that the types of `manifest` come from.
pub(crate) fn load(root: &Path, manifest: &Manifest) -> Declarations {
    declarations(root, named::entries(root, manifest))
}

/// `entries` and every file they import, transitively. A file that cannot be
/// read declares nothing.
pub(crate) fn declarations(
    root: &Path,
    entries: impl IntoIterator<Item = PathBuf>,
) -> Declarations {
    let resolver = resolver();
    let known = closure(&resolver, HashMap::new(), entries.into_iter().collect());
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
    known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> Loaded {
    let done = std::iter::repeat(()).try_fold((known, frontier), |state, ()| {
        round(resolver, state.0, state.1)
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
    mut known: Loaded,
    frontier: BTreeSet<PathBuf>,
) -> ControlFlow<Loaded, (Loaded, BTreeSet<PathBuf>)> {
    if frontier.is_empty() {
        return ControlFlow::Break(known);
    }
    let round: Vec<(PathBuf, Option<Module>)> = frontier
        .into_iter()
        .map(|file| {
            let module = read_module(resolver, &file);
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

/// The names `file` declares, with its specifiers resolved.
fn read_module(resolver: &oxc_resolver::Resolver, file: &Path) -> Option<Module> {
    let source = std::fs::read_to_string(file).ok()?;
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
/// `dir`.
fn types_dir(package_json: Option<&PackageJson>, dir: &Path) -> PathBuf {
    package_json
        .and_then(|package_json| package_json.value.as_ref().ok())
        .and_then(|value| {
            let types = ["types", "typings"]
                .iter()
                .find_map(|key| value.get(key)?.as_str().map(str::to_owned))?;
            dir.join(types).parent().map(Path::to_path_buf)
        })
        .unwrap_or_else(|| dir.to_path_buf())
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
