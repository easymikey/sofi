//! What the commands that write the config file share: where its paths start,
//! the roots it resolves from, the resolution through the shell's requests,
//! and the lines that tell how the pins moved.

use core::ops::ControlFlow;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{
    config_file::{ConfigDoc, Pin, Source},
    npmrc::Routes,
    package_json,
    program::{Cmd, Error, Msg, Next},
    registry,
    resolve::{self, Ask, Packuments, Pins, Requester, Resolution, Roots},
    types::{PackageName, Range},
};
use crate::error::Error as JobError;

/// A root ask of `range` for the package `name`, both as written.
pub(crate) fn root(name: &str, range: &str, by: Requester) -> Result<(PackageName, Ask), Error> {
    let package = named(name, &by)?;
    let parsed = range_of(name, range, &by)?;
    Ok((package, Ask { range: parsed, by }))
}

/// The package name `text` of a dependency of `by`.
fn named(text: &str, by: &Requester) -> Result<PackageName, Error> {
    PackageName::try_from(text).map_err(|source| {
        resolve::Error::Dependency { by: by.clone(), dependency: text.to_owned(), source }.into()
    })
}

/// The npm range `text` that `by` asks of the package `name`.
pub(crate) fn range_of(name: &str, text: &str, by: &Requester) -> Result<Range, Error> {
    Range::try_from(text).map_err(|source| {
        resolve::Error::Dependency { by: by.clone(), dependency: name.to_owned(), source }.into()
    })
}

/// What the library whose package.json is `text` depends on, asked by the
/// library; `path` is its directory as the config file writes it.
pub(crate) fn library_roots(text: &str, path: &Path) -> Result<Roots, Error> {
    package_json::library_dependencies(&path.join("package.json"), text)?
        .iter()
        .map(|(package, range)| root(package, range, Requester::Library { path: path.to_owned() }))
        .collect()
}

/// The version of each pin of `pins`, as the resolver prefers them.
pub(crate) fn versions(pins: &BTreeMap<PackageName, Pin>) -> Pins {
    pins.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect()
}

/// The roots of a config file being gathered: the path libraries left to
/// read, relative to `dir`, and the roots so far.
#[derive(Debug)]
pub(crate) struct Gathering {
    dir: PathBuf,
    left: Vec<PathBuf>,
    roots: Roots,
}

/// The roots of `doc`, whose paths start at `dir`: the range of every entry
/// that has one, then what each path library (and the `extra` one) depends
/// on, read one by one; then the routes of the `.npmrc` in `dir`.
pub(crate) fn gather(
    doc: &ConfigDoc,
    dir: &Path,
    extra: Option<PathBuf>,
) -> Next<Gathering, (Roots, Routes), Error> {
    let gathered = doc
        .dependencies()
        .map_err(|problems| Error::Problems(problems.into_iter().map(JobError::from).collect()))
        .and_then(|entries| root_asks(&entries).map(|roots| (roots, entries)));
    match gathered {
        Ok((roots, entries)) => {
            let left = entries
                .into_iter()
                .filter_map(|(_, source)| match source {
                    Source::Path(path) => Some(PathBuf::from(path)),
                    Source::Registry(_) => None,
                })
                .chain(extra)
                .collect();
            next_library(Gathering { dir: dir.to_owned(), left, roots })
        }
        Err(error) => Next::Done(Err(error)),
    }
}

/// The root asks of the registry entries among `entries`.
fn root_asks(entries: &[(String, Source)]) -> Result<Roots, Error> {
    entries
        .iter()
        .filter_map(|(name, source)| match source {
            Source::Registry(range) => Some((name, range)),
            Source::Path(_) => None,
        })
        .map(|(name, range)| {
            let package = named(name, &Requester::Root)?;
            Ok((package, Ask { range: range.clone(), by: Requester::Root }))
        })
        .collect()
}

/// The read of the next library's package.json, else of `.npmrc`.
fn next_library(gathering: Gathering) -> Next<Gathering, (Roots, Routes), Error> {
    let cmd = gathering.left.first().map_or_else(
        || Cmd::LoadNpmrc(gathering.dir.clone()),
        |path| Cmd::Read(gathering.dir.join(path).join("package.json")),
    );
    Next::Run { model: gathering, say: Vec::new(), cmd }
}

/// The next step of `model` once `msg` answers its request.
pub(crate) fn gathered(model: Gathering, msg: Msg) -> Next<Gathering, (Roots, Routes), Error> {
    let Gathering { dir, left, roots } = model;
    match (left.split_first(), msg) {
        (Some((path, rest)), Msg::Read(text)) => {
            let file = dir.join(path).join("package.json");
            let more = text
                .map_err(Error::from)
                .and_then(|text| text.ok_or(Error::Library(JobError::Missing { path: file })))
                .and_then(|text| library_roots(&text, path));
            match more {
                Ok(more) => next_library(Gathering {
                    roots: roots.into_iter().chain(more).collect(),
                    left: rest.to_vec(),
                    dir,
                }),
                Err(error) => Next::Done(Err(error)),
            }
        }
        (None, Msg::Npmrc(routes)) => {
            Next::Done(routes.map(|routes| (roots, routes)).map_err(Error::from))
        }
        (_, _) => Next::Done(Err(Error::Internal { step: "a library read" })),
    }
}

/// What a resolution starts from: the roots, the versions to keep when they
/// fit, the registry of each package, and the packuments read so far.
#[derive(Debug)]
pub(crate) struct Resolving {
    pub(crate) roots: Roots,
    pub(crate) prefer: Pins,
    pub(crate) routes: Routes,
    pub(crate) known: Packuments,
}

/// A resolution waiting for the packument of `name`.
#[derive(Debug)]
pub(crate) struct Asked {
    resolving: Resolving,
    name: PackageName,
}

/// The packument `given` needs next, at its registry; else the resolution and
/// the routes.
pub(crate) fn resolving(given: Resolving) -> Next<Asked, (Resolution, Routes), Error> {
    match resolve::resolve(&given.roots, &given.prefer, &given.known) {
        ControlFlow::Continue(name) => Next::Run {
            cmd: Cmd::Packument { name: name.clone(), registry: given.routes.registry_for(&name) },
            model: Asked { resolving: given, name },
            say: Vec::new(),
        },
        ControlFlow::Break(result) => {
            Next::Done(result.map(|resolution| (resolution, given.routes)).map_err(Error::from))
        }
    }
}

/// The next step of `model` once `msg` brings the packument it asked for; an
/// unknown package of a scope no `.npmrc` line routes hints at that line.
pub(crate) fn resolved(model: Asked, msg: Msg) -> Next<Asked, (Resolution, Routes), Error> {
    let Asked { resolving: given, name } = model;
    match msg {
        Msg::Packument(Ok(packument)) => {
            resolving(Resolving { known: given.known.with(name, packument), ..given })
        }
        Msg::Packument(Err(error)) => Next::Done(Err(unrouted(&given.routes, &name, error))),
        Msg::Read(_)
        | Msg::Npmrc(_)
        | Msg::Cached(_)
        | Msg::Installed(_)
        | Msg::Lock(_)
        | Msg::Compared(_)
        | Msg::Answered(_)
        | Msg::Unanswered(_) => Next::Done(Err(Error::Internal { step: "a resolution" })),
    }
}

/// The registry's `error` about the packument of `name`; for a scope no
/// `.npmrc` line of `routes` routes, it hints at that line.
pub(crate) fn unrouted(routes: &Routes, name: &PackageName, error: registry::Error) -> Error {
    let source = match name.scope().filter(|_| !routes.is_routed(name)) {
        Some(scope) => error.unrouted(scope),
        None => error,
    };
    Error::LookUp { name: name.clone(), source }
}

/// What to do with a pinned version whose tarball the registry changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TarballChange {
    /// Stop: the tarball may have been tampered with.
    Refuse,
    /// Pin the new integrity, and say so.
    Accept,
}

impl From<bool> for TarballChange {
    /// `--accept-tarball-change` given or not.
    #[expect(clippy::match_bool, reason = "if/else is too nested here")]
    fn from(accept: bool) -> Self {
        match accept {
            true => Self::Accept,
            false => Self::Refuse,
        }
    }
}

/// The directory the paths of the config file are relative to.
pub(crate) fn config_dir(config: &Path) -> &Path {
    config.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

/// One line per pin of `new` that `old` lacks (`+ name version`) or holds at
/// another version (`~ name old -> new`).
pub(crate) fn changes(old: &Pins, new: &BTreeMap<PackageName, Pin>) -> Vec<String> {
    new.iter()
        .filter_map(|(name, pin)| match old.get(name) {
            None => Some(format!("+ {name} {}", pin.version)),
            Some(was) if *was != pin.version => Some(format!("~ {name} {was} -> {}", pin.version)),
            Some(_) => None,
        })
        .collect()
}

/// [`changes`], then one line per pin of `old` that `new` lacks (`- name
/// version`).
pub(crate) fn pin_lines(old: &Pins, new: &BTreeMap<PackageName, Pin>) -> Vec<String> {
    changes(old, new)
        .into_iter()
        .chain(
            old.iter()
                .filter(|(name, _)| !new.contains_key(*name))
                .map(|(name, version)| format!("- {name} {version}")),
        )
        .collect()
}

/// The pins of `new` that `old` holds at the same version with another
/// integrity: an error naming the first when refused, else a line each.
pub(crate) fn tarball_changes(
    old: &BTreeMap<PackageName, Pin>,
    new: &BTreeMap<PackageName, Pin>,
    change: TarballChange,
) -> Result<Vec<String>, Error> {
    let changed: Vec<(&PackageName, &Pin)> = new
        .iter()
        .filter(|(name, pin)| {
            old.get(*name)
                .is_some_and(|was| was.version == pin.version && was.integrity != pin.integrity)
        })
        .collect();
    match (changed.first(), change) {
        (Some((name, pin)), TarballChange::Refuse) => {
            Err(Error::TarballChanged { name: (*name).clone(), version: pin.version.clone() })
        }
        (None | Some(_), _) => Ok(changed
            .iter()
            .map(|(name, pin)| {
                format!("! {name}@{} tarball changed; its new integrity is pinned", pin.version)
            })
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dependencies::types::{Integrity, Version},
        render::words,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// lit at `version` with `integrity`.
    fn lit(
        version: &str,
        integrity: &str,
    ) -> Result<BTreeMap<PackageName, Pin>, Box<dyn std::error::Error>> {
        let pin =
            Pin { version: Version::parse(version)?, integrity: Integrity::try_from(integrity)? };
        Ok(BTreeMap::from([(PackageName::try_from("lit")?, pin)]))
    }

    #[test]
    fn a_changed_tarball_stops_unless_accepted() -> TestResult {
        let (old, new) = (lit("3.3.1", "sha512-old")?, lit("3.3.1", "sha512-new")?);
        let refused =
            tarball_changes(&old, &new, TarballChange::Refuse).map_err(|error| words(&error));
        assert_eq!(
            refused,
            Err(vec![
                "the registry changed the tarball of lit 3.3.1".to_owned(),
                "help: check the new tarball, then rerun with --accept-tarball-change".to_owned(),
            ])
        );
        assert_eq!(
            tarball_changes(&old, &new, TarballChange::Accept)?,
            ["! lit@3.3.1 tarball changed; its new integrity is pinned"]
        );
        Ok(())
    }

    #[test]
    fn another_version_is_a_move_not_a_tarball_change() -> TestResult {
        let (old, new) = (lit("3.3.1", "sha512-old")?, lit("3.3.2", "sha512-new")?);
        let versions: Pins =
            old.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect();
        assert_eq!(tarball_changes(&old, &new, TarballChange::Refuse)?, Vec::<String>::new());
        assert_eq!(pin_lines(&versions, &new), ["~ lit 3.3.1 -> 3.3.2"]);
        assert_eq!(pin_lines(&versions, &BTreeMap::new()), ["- lit 3.3.1"]);
        assert_eq!(changes(&Pins::new(), &new), ["+ lit 3.3.2"]);
        Ok(())
    }

    #[test]
    fn a_malformed_library_package_json_is_an_error_naming_the_file() {
        let error =
            library_roots("{", Path::new("../kit")).map(|_| ()).map_err(|error| error.to_string());
        assert!(
            error.is_err_and(|text| text.starts_with("../kit/package.json is not JSON at line "))
        );
    }

    #[test]
    fn a_library_dependency_that_cannot_be_read_names_the_library_and_why() -> TestResult {
        let text = r#"{"name": "kit", "dependencies": {"a": "banana"}}"#;
        let error = library_roots(text, Path::new("../kit")).err().ok_or("banana is a range")?;
        assert_eq!(
            words(&error),
            [
                "the library at ../kit has a dependency a that cannot be read",
                "banana is not an npm range",
            ]
        );
        Ok(())
    }

    /// The gathering of a config file whose one entry is the library `../kit`.
    fn kit_gathering() -> Result<Gathering, Box<dyn std::error::Error>> {
        let config = "[dependencies]\nkit = { path = \"../kit\", output = \"src/kit.rs\" }\n";
        let doc = ConfigDoc::parse(Path::new("sofi.toml"), config)?;
        let (model, _, _) = gather(&doc, Path::new("."), None).step().map_err(|_| "ended")?;
        Ok(model)
    }

    #[test]
    fn a_library_without_a_package_json_says_it_does_not_exist() -> TestResult {
        let ended = gathered(kit_gathering()?, Msg::Read(Ok(None)));
        let error = ended.step().err().ok_or("still running")?.err().ok_or("no error")?;
        assert_eq!(words(&error), ["./../kit/package.json does not exist"]);
        Ok(())
    }

    #[test]
    fn another_answer_while_gathering_is_a_bug() -> TestResult {
        let ended = gathered(kit_gathering()?, Msg::Cached(true));
        let error = ended.step().err().ok_or("still running")?.err().ok_or("no error")?;
        assert_eq!(
            words(&error),
            [
                "internal error, a library read got the answer to another request",
                "help: this is a bug of sofi; please report it",
            ]
        );
        Ok(())
    }

    #[test]
    fn a_bad_root_range_is_refused_when_the_roots_are_read() -> TestResult {
        let config = "[dependencies]\nlit = { version = \"^x\", output = \"src/lit.rs\" }\n";
        let doc = ConfigDoc::parse(Path::new("sofi.toml"), config)?;
        let ended = gather(&doc, Path::new("."), None).step().err().ok_or("still running")?;
        assert_eq!(
            ended.map(|_| ()).map_err(|error| words(&error)),
            Err(vec![
                "the entries of the config file have problems".to_owned(),
                "Error:".to_owned(),
                "cannot use the entry lit of sofi.toml".to_owned(),
                "^x is not an npm range".to_owned(),
            ])
        );
        Ok(())
    }
}
