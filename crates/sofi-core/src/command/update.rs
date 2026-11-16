//! `sofi update`: pins moved to the newest versions their ranges allow,
//! without rewriting a range.

use alloc::collections::{BTreeMap, BTreeSet};
use core::ops::ControlFlow;
use std::path::PathBuf;

use crate::{
    command::{Command, Libraries, add},
    config::{Config, ConfigDoc},
    elements::{Manifest, Manifests, Request},
    error,
    fetch::{self, Package, Packages, Tarball},
    file::{self, Paths},
    package::{PackageName, Pin},
    plan::{
        Plan, Project, Resolvable,
        answer::{Described, Fetched, Read, Resolved},
    },
    report::{Report, Warning},
    resolve::{self, Packuments, Pins, Roots, tree_of},
};

/// Moves the pinned versions to the newest the ranges allow.
#[derive(Debug, Clone, clap::Args)]
pub struct Update {
    /// The packages to update, for example `@acme/ui-kit`; none updates every pin
    pub names: Vec<String>,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    #[arg(long)]
    pub accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

impl Command for Update {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                        pure:   the flags
            .read() //                             effect: sofi.toml
            .try_map(Loosened::of) //              pure:   the names are known; the config without a name's pin
            .read() //                             effect: the package.json of every path library
            .try_map(Loosened::rooted) //          pure:   every requirement the search starts from
            .routes() //                           effect: .npmrc
            .resolve() //                          effect: packuments of the trees
            .try_map(Moved::of) //                 pure:   the search -> the new pins, and what moved
            .fetch() //                            effect: tarballs into the cache
            .map(Moved::installed) //              pure:   Fetched<Moved> -> Moved
            .describe() //                         effect: old and new elements of the entries that moved
            .map(updated) //                       pure:   Described<Moved> -> Report
            .report() //                           pure:   the report as it is
    }
}

/// Why the pins cannot be updated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A name that is no entry and no pin; it may be no package name either.
    #[error("{name} is not in [dependencies] or [pins]")]
    UnknownPackage {
        /// The name, as written.
        name: String,
    },
}

impl Paths for Update {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }
}

/// The config, and the packages whose pins the search may move.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Loosened {
    path: PathBuf,
    doc: ConfigDoc,
    config: Config,
    /// The pins as the file has them.
    stored: BTreeMap<PackageName, Pin>,
    /// The packages whose trees move; none moves every pin.
    names: BTreeSet<PackageName>,
    /// The path libraries, whose dependencies the search needs too.
    libraries: Libraries,
    tarball: Tarball,
}

/// `names` as package names, each an entry or a pin of `doc`.
fn known(names: Vec<String>, doc: &ConfigDoc) -> Result<BTreeSet<PackageName>, Error> {
    let (pins, entries) = (doc.pins(), doc.names());
    names
        .into_iter()
        .map(|name| {
            PackageName::try_from(name.as_str())
                .ok()
                .filter(|parsed| pins.contains_key(parsed) || entries.contains(&name))
                .ok_or(Error::UnknownPackage { name })
        })
        .collect()
}

impl Loosened {
    /// The config file read: the names must be in it.
    fn of(read: Read<Update>) -> Result<Self, error::Error> {
        let (Update { names, config, accept_tarball_change, .. }, files) = read.into_parts();
        let missing = || file::Error::Missing { path: config.clone() };
        let (path, bytes) = files.into_iter().next().ok_or_else(missing)?.or_empty();
        let text =
            String::from_utf8(bytes).map_err(|_| file::Error::NotText { path: path.clone() })?;
        let doc = ConfigDoc::parse(&path, &text).map_err(add::whole_file)?;
        let names = known(names, &doc)?;
        let libraries = Libraries::of(&doc)?;
        Ok(Self {
            config: add::config_of(&path, &doc)?,
            stored: doc.pins(),
            path,
            doc,
            names,
            libraries,
            tarball: Tarball::from(accept_tarball_change),
        })
    }

    /// The package.json of the path libraries read: their dependencies join the requirements.
    fn rooted(read: Read<Self>) -> Result<Self, error::Error> {
        let (loosened, files) = read.into_parts();
        Ok(Self { libraries: loosened.libraries.rooted(files)?, ..loosened })
    }
}

impl Paths for Loosened {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

impl Resolvable for Loosened {
    fn config(&self) -> &Config {
        &self.config
    }

    fn requirements(&self) -> Roots {
        self.libraries.requirements(&self.config, &Vec::new())
    }

    /// The pins outside the trees of the named packages, which are walked
    /// through the old pins; none when no package is named.
    fn kept_within(
        &self,
        known: &Packuments,
    ) -> ControlFlow<Result<Pins, resolve::Error>, PackageName> {
        let old: Pins =
            self.stored.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect();
        tree_of(&self.names, &old, known)
            .map_break(|tree| tree.map(|tree| outside(&self.names, old, &tree)))
    }
}

/// The pins of `old` that stay: none when `names` is empty, else those
/// outside `tree`.
fn outside(names: &BTreeSet<PackageName>, old: Pins, tree: &BTreeSet<PackageName>) -> Pins {
    old.into_iter().filter(|(name, _)| !names.is_empty() && !tree.contains(name)).collect()
}

/// A line for each pin of `old` that `new` lacks.
pub(super) fn gone(
    old: &BTreeMap<PackageName, Pin>,
    new: &BTreeMap<PackageName, Pin>,
) -> Vec<String> {
    old.iter()
        .filter(|(name, _)| !new.contains_key(*name))
        .map(|(name, pin)| format!("- {name} {}", pin.version))
        .collect()
}

/// The new pins, what moved, and what is to be written.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Moved {
    /// The config file and its new text; none when no pin changed.
    write: Option<(PathBuf, String)>,
    pins: BTreeMap<PackageName, Pin>,
    packages: Vec<Package>,
    /// The entries whose version moved, with the old and the new pin.
    libraries: Vec<(PackageName, Pin, Pin)>,
    /// What is said of the pins.
    lines: Vec<String>,
    tarball: Tarball,
}

impl Moved {
    /// The search done: a pin whose tarball changed stops it unless accepted.
    fn of(resolved: Resolved<Loosened>) -> Result<Self, fetch::Error> {
        let (loosened, routing, resolution) = resolved.into_parts();
        let pins = resolution.pins();
        let Loosened { path, doc, stored, tarball, .. } = loosened;
        let accepted = add::tarball_changes(&stored, &pins, tarball)?;
        let said: Vec<String> = add::changes(&stored, &pins)
            .into_iter()
            .chain(gone(&stored, &pins))
            .chain(accepted)
            .collect();
        let packages = add::packages(&pins, &routing);
        // No pin changed: no version moved either, and nothing is written.
        let libraries = moved_entries(&doc.names(), &stored, &pins);
        let write = (!said.is_empty()).then(|| (path, doc.with_pins(&pins).text()));
        let lines = Some(said)
            .filter(|said| !said.is_empty())
            .unwrap_or_else(|| vec!["everything is current".to_owned()]);
        Ok(Self { write, pins, packages, libraries, lines, tarball })
    }

    /// The packages are in the cache: what was downloaded is said first.
    fn installed(fetched: Fetched<Self>) -> Self {
        let told = add::fetched_lines(&fetched, &fetched.value().pins);
        let moved = fetched.into_value();
        let lines = told.into_iter().chain(moved.lines.iter().cloned()).collect();
        Self { lines, ..moved }
    }
}

/// The entries of `names` whose version moved from `old` to `new`.
fn moved_entries(
    names: &[String],
    old: &BTreeMap<PackageName, Pin>,
    new: &BTreeMap<PackageName, Pin>,
) -> Vec<(PackageName, Pin, Pin)> {
    names
        .iter()
        .filter_map(|entry| PackageName::try_from(entry.as_str()).ok())
        .filter_map(|name| {
            let (was, now) = (old.get(&name)?.clone(), new.get(&name)?.clone());
            (was.version != now.version).then_some((name, was, now))
        })
        .collect()
}

/// The changes of the cached `name` from the pin `old` to the pin `new`.
fn request(name: &PackageName, old: &Pin, new: &Pin) -> Request {
    let cached = |Pin { version, integrity }: &Pin| Manifest::Cached {
        name: name.clone(),
        version: version.clone(),
        integrity: Box::new(integrity.clone()),
    };
    Request { manifest: cached(new), since: Box::new(cached(old)), select: Box::default() }
}

impl Packages for Moved {
    fn packages(&self) -> Vec<Package> {
        self.packages.clone()
    }

    fn tarball(&self) -> Tarball {
        self.tarball
    }
}

impl Manifests for Moved {
    fn requests(&self) -> Vec<Request> {
        self.libraries.iter().map(|(name, old, new)| request(name, old, new)).collect()
    }
}

/// The element changes of each entry that moved, after the lines of the pins.
fn updated(described: Described<Moved>) -> Report {
    let (Moved { write, lines, libraries, .. }, modules) = described.into_parts();
    let compared = || modules.iter().zip(&libraries);
    let changes = compared()
        .filter_map(|(module, _)| module.as_ref().ok())
        .flat_map(|module| module.changes.iter().map(ToString::to_string));
    let warnings = compared().filter_map(|(module, (name, ..))| {
        let why = module.as_ref().err()?;
        Some(Warning::NotCompared { name: name.clone(), why: why.clone() })
    });
    Report {
        files: write.into_iter().map(|(path, text)| (path, (text.into_bytes(), None))).collect(),
        lines: lines.into_iter().chain(changes).collect(),
        warnings: warnings.collect(),
        ..Report::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{self, Module};
    use crate::fetch::{Check, Fresh};
    use crate::package::Version;
    use crate::{
        app::{failed, reported, requested, run},
        elements::{Change, Impact, Tag},
        event::Verbosity,
        exchange::{self, Auth, Responses, Route},
        fetch::{Kind, Unpacked},
        file::File,
        package::{Integrity, RegistryUrl},
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-x\" }\n";
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-x"}},"3.1.0":{"dist":{"tarball":"https://r/lit31.tgz","integrity":"sha512-y"}}}}"#;

    fn update(names: &[&str]) -> Update {
        Update {
            names: names.iter().map(|name| (*name).to_owned()).collect(),
            config: "sofi.toml".into(),
            accept_tarball_change: false,
            cache: None,
        }
    }

    fn module(changes: &[(Impact, &str, &str)]) -> Module {
        Module {
            manifest: Manifest::File("m.json".into()),
            changes: changes
                .iter()
                .map(|(impact, tag, what)| Change {
                    impact: *impact,
                    tag: Tag((*tag).to_owned()),
                    what: (*what).to_owned(),
                })
                .collect(),
            kept: elements::Kept::Elements,
        }
    }

    fn route() -> Route {
        Route { registry: RegistryUrl::npmjs(), auth: Auth::Anonymous }
    }

    fn lit(version: &str) -> Result<Package, Box<dyn core::error::Error>> {
        Ok(Package {
            name: PackageName::try_from("lit")?,
            version: Version::parse(version)?,
            route: route(),
            check: Check::Registry,
        })
    }

    fn cached(version: &str, integrity: &str) -> Result<Manifest, Box<dyn core::error::Error>> {
        Ok(Manifest::Cached {
            name: PackageName::try_from("lit")?,
            version: Version::parse(version)?,
            integrity: Box::new(Integrity::try_from(integrity)?),
        })
    }

    /// The manifest of lit 3.0.0 as the config pins it, and the one of 3.1.0.
    fn lit_request() -> Result<Request, Box<dyn core::error::Error>> {
        Ok(Request {
            manifest: cached("3.1.0", "sha512-y")?,
            since: Box::new(cached("3.0.0", "sha512-x")?),
            select: Box::default(),
        })
    }

    /// The answers of a project that pins lit 3.0.0 under `^3`, whose registry
    /// has 3.0.0 and 3.1.0, and whose cache has both.
    fn responses(config: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let name = PackageName::try_from("lit")?;
        let unpacked = Unpacked { fresh: Fresh::Cached, kind: Kind::Library };
        let install = ["3.0.0", "3.1.0"]
            .into_iter()
            .map(|version| lit(version).map(|package| ((package, Tarball::Refuse), Ok(unpacked))))
            .collect::<Result<_, _>>()?;
        Ok(Responses {
            read: [(
                "sofi.toml".into(),
                Ok(File::Found {
                    path: "sofi.toml".into(),
                    bytes: config.as_bytes().to_vec(),
                    mode: None,
                }),
            )]
            .into_iter()
            .collect(),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, route()), Ok(LIT.to_owned()))].into_iter().collect(),
            install,
            ..Responses::default()
        })
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(update(&[]), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((exchange::Request::Read("sofi.toml".into()), 0)));
    }

    #[test]
    fn a_name_that_is_nowhere_in_the_config_is_refused() -> Fallible {
        let round = run(update(&["nope"]), &responses(CONFIG)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        assert_eq!(error.to_string(), "nope is not in [dependencies] or [pins]");
        Ok(())
    }

    #[test]
    fn a_pin_that_fits_no_newer_version_writes_nothing() -> Fallible {
        let tight = CONFIG.replace("^3", "~3.0.0");
        let round = run(update(&[]), &responses(&tight)?, Verbosity::Normal);

        let report = reported(round).ok_or("not done")?;

        assert_eq!(report.lines, ["[pins]: 0 fetched, 1 already cached", "everything is current"]);
        assert!(report.files.is_empty());
        Ok(())
    }

    #[test]
    fn a_moved_pin_is_written_and_its_element_changes_listed() -> Fallible {
        let changes = module(&[
            (Impact::Breaking, "x-a", "attribute `size` removed"),
            (Impact::Additive, "x-b", "element added"),
        ]);
        let describe = [(lit_request()?, Ok(changes))].into_iter().collect();
        let responses = Responses { describe, ..responses(CONFIG)? };
        let round = run(update(&["lit"]), &responses, Verbosity::Normal);

        let report = reported(round).ok_or("not done")?;

        assert_eq!(
            report.lines,
            [
                "[pins]: 0 fetched, 1 already cached",
                "~ lit 3.0.0 -> 3.1.0",
                "breaking <x-a> attribute `size` removed",
                "additive <x-b> element added"
            ]
        );
        let (bytes, _) =
            report.files.get(std::path::Path::new("sofi.toml")).ok_or("not written")?;
        let text = String::from_utf8(bytes.clone())?;
        assert!(text.contains("lit = { version = \"3.1.0\", integrity = \"sha512-y\" }"), "{text}");
        assert!(text.contains("version = \"^3\""), "{text}");
        Ok(())
    }

    #[test]
    fn elements_that_cannot_be_compared_are_a_warning_block_not_a_failure() -> Fallible {
        let none = Err(elements::Error::NoElements { manifest: Manifest::File("m.json".into()) });
        let describe = [(lit_request()?, none)].into_iter().collect();
        let responses = Responses { describe, ..responses(CONFIG)? };
        let round = run(update(&[]), &responses, Verbosity::Normal);

        let report = reported(round).ok_or("not done")?;

        assert_eq!(report.lines, ["[pins]: 0 fetched, 1 already cached", "~ lit 3.0.0 -> 3.1.0"]);
        assert_eq!(
            report.warnings,
            [Warning::NotCompared {
                name: PackageName::try_from("lit")?,
                why: elements::Error::NoElements { manifest: Manifest::File("m.json".into()) },
            }]
        );
        assert_eq!(report.files.len(), 1);
        Ok(())
    }

    #[test]
    fn a_tarball_the_registry_changed_stops_the_update() -> Fallible {
        let changed = CONFIG.replace("sha512-x", "sha512-old").replace("^3", "~3.0.0");
        let round = run(update(&[]), &responses(&changed)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        assert_eq!(error.to_string(), "the registry changed the tarball of lit 3.0.0");
        Ok(())
    }
}
