//! What the commands that write the config file share: where its paths start,
//! the roots it resolves from, the resolution through the shell's requests,
//! and the lines that tell how the pins moved.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{
    config_file::{self, ConfigDoc, Pin, Source},
    npmrc::Routes,
    program::{Cmd, Error, Msg, Next},
    registry,
    resolve::{self, Ask, Packuments, Pins, Requester, Resolution, Roots, Search},
    types::{PackageName, Range},
};

/// A root ask of `range` for the package `name`, both as written.
pub(crate) fn root(name: &str, range: &str, by: Requester) -> Result<(PackageName, Ask), Error> {
    let package = PackageName::parse(name).map_err(Error::NotAName)?;
    let parsed = Range::parse(range).map_err(|message| resolve::Error::Range {
        name: name.to_owned(),
        range: range.to_owned(),
        by: Box::new(by.clone()),
        message,
    })?;
    Ok((package, Ask { range: parsed, by }))
}

/// What the library whose package.json is `text` depends on, asked by the
/// library; `path` is its directory as the config file writes it.
pub(crate) fn library_roots(text: &str, path: &str) -> Result<Roots, Error> {
    let name = super::package_field(Some(text), &["name"]).unwrap_or_default();
    let version = super::package_field(Some(text), &["version"]);
    let label = format!(
        "{name}{} (path {path})",
        version.map(|version| format!("@{version}")).unwrap_or_default()
    );
    config_file::library_dependencies(&PathBuf::from(path).join("package.json"), text)?
        .iter()
        .map(|(package, range)| root(package, range, Requester::Library(label.clone())))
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
    left: Vec<String>,
    roots: Roots,
}

/// The roots of `doc`, whose paths start at `dir`: the range of every entry
/// that has one, then what each path library (and the `extra` one) depends
/// on, read one by one; then the routes of the `.npmrc` in `dir`.
pub(crate) fn gather(
    doc: &ConfigDoc,
    dir: &Path,
    extra: Option<String>,
) -> Next<Gathering, (Roots, Routes), Error> {
    let entries = doc.dependencies();
    let ranges = entries
        .iter()
        .filter_map(|(name, source)| match source {
            Source::Range(range) => Some(root(name, range, Requester::Root)),
            Source::Path(_) | Source::Neither => None,
        })
        .collect::<Result<Roots, _>>();
    let left = entries
        .into_iter()
        .filter_map(|(_, source)| match source {
            Source::Path(path) => Some(path),
            Source::Range(_) | Source::Neither => None,
        })
        .chain(extra)
        .collect();
    match ranges {
        Ok(roots) => next_library(Gathering { dir: dir.to_owned(), left, roots }),
        Err(error) => Next::Done(Err(error)),
    }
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
                .and_then(|text| text.ok_or_else(|| Error::config(&file, &"no such file")))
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
        (_, _) => Next::Done(Err(Error::Unexpected("a library read"))),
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
        Search::Need(name) => Next::Run {
            cmd: Cmd::Packument { name: name.clone(), registry: given.routes.registry_for(&name) },
            model: Asked { resolving: given, name },
            say: Vec::new(),
        },
        Search::Done(result) => {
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
        | Msg::Unanswered(_) => Next::Done(Err(Error::Unexpected("a resolution"))),
    }
}

/// The registry's `error` about the packument of `name`; for a scope no
/// `.npmrc` line of `routes` routes, it hints at that line.
pub(crate) fn unrouted(routes: &Routes, name: &PackageName, error: registry::Error) -> Error {
    match name.scope().filter(|_| !routes.is_routed(name)) {
        Some(scope) => error.unrouted(scope),
        None => error,
    }
    .into()
}

/// What to do with a pinned version whose tarball the registry changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TarballChange {
    /// Stop: the tarball may have been tampered with.
    Refuse,
    /// Pin the new integrity, and say so.
    Accept,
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
    let changed: Vec<String> = new
        .iter()
        .filter(|(name, pin)| {
            old.get(*name)
                .is_some_and(|was| was.version == pin.version && was.integrity != pin.integrity)
        })
        .map(|(name, pin)| format!("{name}@{}", pin.version))
        .collect();
    match (changed.first(), change) {
        (Some(package), TarballChange::Refuse) => Err(Error::TarballChanged(package.clone())),
        (None | Some(_), _) => Ok(changed
            .iter()
            .map(|package| format!("! {package} tarball changed; its new integrity is pinned"))
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dependencies::types::{Integrity, Version};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// lit at `version` with `integrity`.
    fn lit(
        version: &str,
        integrity: &str,
    ) -> Result<BTreeMap<PackageName, Pin>, Box<dyn std::error::Error>> {
        let pin =
            Pin { version: Version::parse(version)?, integrity: Integrity::parse(integrity)? };
        Ok(BTreeMap::from([(PackageName::parse("lit")?, pin)]))
    }

    #[test]
    fn a_changed_tarball_stops_unless_accepted() -> TestResult {
        let (old, new) = (lit("3.3.1", "sha512-old")?, lit("3.3.1", "sha512-new")?);
        let refused =
            tarball_changes(&old, &new, TarballChange::Refuse).map_err(|error| error.to_string());
        assert_eq!(
            refused,
            Err("registry changed the tarball of lit@3.3.1; check it, then rerun with --accept-tarball-change".to_owned())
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
        let error = library_roots("{", "../kit").map(|_| ()).map_err(|error| error.to_string());
        assert!(error.is_err_and(|text| text.starts_with("../kit/package.json: ")));
    }

    #[test]
    fn a_bad_root_range_is_refused_when_the_roots_are_read() -> TestResult {
        let config = "[dependencies]\nlit = { version = \"^x\", output = \"src/lit.rs\" }\n";
        let doc = ConfigDoc::parse(Path::new("sofi.toml"), config)?;
        let ended = gather(&doc, Path::new("."), None).step().err().ok_or("still running")?;
        assert_eq!(
            ended.map(|_| ()).map_err(|error| error.to_string()),
            Err("lit: cannot read the range ^x (asked by the project): Invalid semantic version or range".to_owned())
        );
        Ok(())
    }
}
