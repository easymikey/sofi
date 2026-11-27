//! `sofi update`: pins moved to the newest versions their ranges allow,
//! without rewriting a range.

use alloc::collections::BTreeSet;
use core::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, Libraries, add, diff, prune::pin_change_json},
    config::{Config, Section, SofiTomlMut},
    elements::{Manifest, Manifests, Request},
    error,
    fetch::{self, Package, Packages, Tarball},
    file::{self, Paths},
    npmrc::Registries,
    package_name::{PackageId, PackageName},
    pin::{Pin, PinDiff, Pins},
    plan::{
        Plan, Project, Resolvable,
        answer::{Described, Fetched, Read, Resolved},
    },
    report::{Format, IntoReport, Report, Warning},
    resolve::{self, Packuments, Preferences, Requirements, tree_of},
};

/// Moves the pinned versions to the newest the ranges allow.
#[derive(Debug, Clone, clap::Args)]
pub struct Update {
    /// The packages to update, for example `@acme/ui-kit`; none updates every pin
    pub names: Vec<String>,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How pin and element changes are printed: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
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
            .resolve() //                          effect: packuments of the trees
            .try_map(Moved::of) //                 pure:   the search -> the new pins, and what moved
            .fetch() //                            effect: tarballs into the cache
            .map(Moved::installed) //              pure:   Fetched<Moved> -> Moved
            .describe() //                         effect: old and new elements of the entries that moved
            .report() //                           pure:   Described<Moved> -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why the pins cannot be updated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A name that is no entry and no pin; it may be no package name either.
    #[error(
        "{name} is not in {} or {} of {}",
        Section::Dependencies.in_file(path),
        Section::Pins.in_file(path),
        path.display()
    )]
    UnknownPackage {
        /// The name, as written.
        name: String,
        /// The config file.
        path: PathBuf,
    },
}

impl Paths for Update {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }

    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }

    fn npmrc(&self) -> Option<PathBuf> {
        Some(self.config.parent().map(Path::to_path_buf).unwrap_or_default())
    }
}

/// The config, and the packages whose pins the search may move.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Loosened {
    path: PathBuf,
    doc: SofiTomlMut,
    config: Config,
    /// The pins as the file has them.
    stored: Pins,
    /// The packages whose trees move; none moves every pin.
    names: BTreeSet<PackageName>,
    /// The path libraries, whose dependencies the search needs too.
    libraries: Libraries,
    tarball: Tarball,
}

/// `names` as package names, each an entry or a pin of `doc`.
fn known(
    names: Vec<String>,
    doc: &SofiTomlMut,
    path: &Path,
) -> Result<BTreeSet<PackageName>, Error> {
    let (pins, entries) = (doc.pins(), doc.names());
    names
        .into_iter()
        .map(|name| {
            name.as_str()
                .parse::<PackageName>()
                .ok()
                .filter(|parsed| pins.get(parsed).is_some() || entries.contains(&name))
                .ok_or_else(|| Error::UnknownPackage {
                    name: name.clone(),
                    path: path.to_path_buf(),
                })
        })
        .collect()
}

impl Loosened {
    /// The config file read: the names must be in it.
    fn of(read: Read<Update>) -> Result<Self, error::Error> {
        let (Update { names, config, accept_tarball_change, .. }, files, registries) =
            read.into_registered();
        let missing = || file::Error::Missing { path: config.clone() };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(add::whole_file)?;
        let names = known(names, &doc, &path)?;
        let libraries = Libraries::of(&doc)?;
        Ok(Self {
            config: add::config_of(&path, &doc, registries)?,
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
    fn kept_preferences(&self) -> Preferences {
        self.config.pins().clone()
    }

    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, &Vec::new())
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }

    /// The pins outside the trees of the named packages, which are walked
    /// through the old pins; none when no package is named.
    fn kept_within(
        &self,
        known: &Packuments,
    ) -> ControlFlow<Result<Preferences, resolve::Error>, PackageName> {
        let old: Preferences =
            self.stored.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect();
        tree_of(&self.names, &old, known)
            .map_break(|tree| tree.map(|tree| outside(&self.names, old, &tree)))
    }
}

/// The pins of `old` that stay: none when `names` is empty, else those
/// outside `tree`.
fn outside(
    names: &BTreeSet<PackageName>,
    old: Preferences,
    tree: &BTreeSet<PackageName>,
) -> Preferences {
    old.into_iter().filter(|(name, _)| !names.is_empty() && !tree.contains(name)).collect()
}

/// The new pins, what moved, and what is to be written.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Moved {
    /// The config file and its new text; none when no pin changed.
    write: Option<(PathBuf, String)>,
    pins: Pins,
    packages: Vec<Package>,
    /// The entries whose version moved, with the old and the new pin.
    libraries: Vec<(PackageName, Pin, Pin)>,
    changes: Vec<PinDiff>,
    progress: Vec<String>,
    tarball: Tarball,
}

impl Moved {
    /// The search done: a pin whose tarball changed stops it unless accepted.
    fn of(resolved: Resolved<Loosened>) -> Result<Self, fetch::Error> {
        let (loosened, resolution) = resolved.into_parts();
        let pins = Pins::from(&resolution);
        let Loosened { path, doc, stored, tarball, .. } = loosened;
        let changes: Vec<PinDiff> =
            stored.diff(&pins).map(|change| tarball.allow(change)).collect::<Result<_, _>>()?;
        let packages = add::packages(&pins, loosened.config.registries());
        // No pin changed: no version moved either, and nothing is written.
        let entries = doc.names();
        let libraries = changes
            .iter()
            .filter_map(PinDiff::updated)
            .filter(|(name, ..)| entries.iter().any(|entry| entry == name.as_str()))
            .map(|(name, from, to)| (name.clone(), from.clone(), to.clone()))
            .collect();
        let write = (!changes.is_empty()).then(|| (path, doc.with_pins(&pins).text()));
        Ok(Self { write, pins, packages, libraries, changes, progress: Vec::new(), tarball })
    }

    /// The packages are in the cache: what was downloaded is said first.
    fn installed(fetched: Fetched<Self>) -> Self {
        let progress = add::fetched_lines(&fetched, &fetched.value().pins);
        Self { progress, ..fetched.into_value() }
    }
}

/// The changes of the cached `name` from the pin `old` to the pin `new`.
fn request(name: &PackageName, old: &Pin, new: &Pin) -> Request {
    let cached = |Pin { version, integrity }: &Pin| {
        let id = PackageId { name: name.clone(), version: version.clone() };
        Manifest::Cached(Box::new((id, integrity.clone())))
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

impl IntoReport for Described<Moved> {
    fn report(self, format: Format) -> Report {
        let (Moved { write, changes, progress, libraries, .. }, modules) = self.into_parts();
        let (pins, stderr) = match format {
            Format::Text => (
                progress
                    .into_iter()
                    .chain(changes.iter().map(ToString::to_string))
                    .chain(changes.is_empty().then(|| "everything is current".to_owned()))
                    .collect::<Vec<_>>(),
                Vec::new(),
            ),
            Format::Json => (changes.iter().map(pin_change_json).collect(), progress),
        };
        let compared = modules.iter().zip(&libraries);
        let elements = compared
            .clone()
            .filter_map(|(module, (name, ..))| Some((name, module.as_ref().ok()?)))
            .flat_map(|(name, module)| module.changes.iter().zip(core::iter::repeat(name)))
            .map(|(change, name)| match format {
                Format::Text => change.to_string(),
                Format::Json => diff::change_json(change, Some(name)),
            });
        let warnings = compared
            .filter_map(|(module, (name, ..))| Some((name, module.as_ref().err()?)))
            .map(|(name, why)| Warning::NotCompared { name: name.clone(), why: why.clone() });
        Report {
            files: write
                .into_iter()
                .map(|(path, text)| (path, (text.into_bytes(), None)))
                .collect(),
            lines: pins.into_iter().chain(elements).collect(),
            stderr,
            warnings: warnings.collect(),
            ..Report::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{self, Module};
    use crate::fetch::Fresh;
    use crate::range::Version;
    use crate::{
        cli::{failed, reported, requested, run, sofi_toml_only},
        elements::{Change, InvalidTagName, Magnitude},
        event::Verbosity,
        exchange::{self, Registry, Responses},
        fetch::{Kind, Unpacked},
        file::File,
        integrity::Integrity,
        registry_url::RegistryUrl,
        secret::Text,
    };
    use rstest::rstest;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}},"3.1.0":{"dist":{"tarball":"https://r/lit31.tgz","integrity":"sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    fn update(names: &[&str]) -> Update {
        Update {
            names: names.iter().map(|name| (*name).to_owned()).collect(),
            config: "sofi.toml".into(),
            format: Format::Text,
            accept_tarball_change: false,
            cache: None,
        }
    }

    fn change(
        &(magnitude, tag, message): &(Magnitude, &str, &str),
    ) -> Result<Change, InvalidTagName> {
        Ok(Change { magnitude, tag: tag.parse()?, message: message.to_owned() })
    }

    fn module(changes: &[(Magnitude, &str, &str)]) -> Result<Module, InvalidTagName> {
        Ok(Module {
            manifest: Manifest::File("m.json".into()),
            changes: changes.iter().map(change).collect::<Result<_, _>>()?,
            kept: elements::Kept::Elements,
        })
    }

    fn registry() -> Registry {
        Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() }
    }

    fn lit(version: &str, integrity: &str) -> Result<Package, Box<dyn core::error::Error>> {
        Ok(Package {
            id: PackageId {
                name: "lit".parse::<PackageName>()?,
                version: Version::parse(version)?,
            },
            registry: registry(),
            integrity: integrity.parse::<Integrity>()?,
        })
    }

    fn cached(version: &str, integrity: &str) -> Result<Manifest, Box<dyn core::error::Error>> {
        let id =
            PackageId { name: "lit".parse::<PackageName>()?, version: Version::parse(version)? };
        Ok(Manifest::Cached(Box::new((id, integrity.parse::<Integrity>()?))))
    }

    /// The manifest of lit 3.0.0 as the config pins it, and the one of 3.1.0.
    fn lit_request() -> Result<Request, Box<dyn core::error::Error>> {
        Ok(Request {
            manifest: cached(
                "3.1.0",
                "sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            )?,
            since: Box::new(cached(
                "3.0.0",
                "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            )?),
            select: Box::default(),
        })
    }

    /// The answers of a project that pins lit 3.0.0 under `^3`, whose registry
    /// has 3.0.0 and 3.1.0, and whose cache has both.
    fn responses(config: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let name = "lit".parse::<PackageName>()?;
        let unpacked = Unpacked { fresh: Fresh::Cached, kind: Kind::Library };
        let entry = |package| ((package, Tarball::Refuse), Ok(unpacked));
        let fetch = [("3.0.0", "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="), ("3.1.0", "sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==")]
            .into_iter()
            .map(|(version, integrity)| lit(version, integrity).map(entry))
            .collect::<Result<_, _>>()?;
        Ok(Responses {
            read: sofi_toml_only([(
                "sofi.toml".into(),
                Ok(File::Found {
                    path: "sofi.toml".into(),
                    bytes: config.as_bytes().to_vec(),
                    mode: None,
                }),
            )]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry()), Ok(LIT.to_owned()))].into_iter().collect(),
            fetch,
            ..Responses::default()
        })
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(update(&[]), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((exchange::Request::Read("sofi.toml".into()), 0)));
    }

    #[rstest]
    #[case::unknown_name(&["nope"], &[], "nope is not in [dependencies] or [pins] of sofi.toml")]
    #[case::changed_tarball(
        &[],
        &[("sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==", "sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="), ("^3", "~3.0.0")],
        "the registry changed the tarball of lit@3.0.0"
    )]
    fn an_update_that_cannot_go_on_is_refused(
        #[case] names: &[&str],
        #[case] replacements: &[(&str, &str)],
        #[case] expected: &str,
    ) -> Fallible {
        let config =
            replacements.iter().fold(CONFIG.to_owned(), |text, (from, to)| text.replace(from, to));
        let round = run(update(names), &responses(&config)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        assert_eq!(error.to_string(), expected);
        Ok(())
    }

    #[test]
    fn a_config_file_that_is_not_there_is_refused() -> Fallible {
        let missing = File::Missing { path: "sofi.toml".into() };
        let responses = Responses {
            read: sofi_toml_only([("sofi.toml".into(), Ok(missing))]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            ..Responses::default()
        };
        let round = run(update(&[]), &responses, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot use the files of the project", "sofi.toml does not exist"]
        );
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
            (Magnitude::Major, "x-a", "attribute `size` removed"),
            (Magnitude::Minor, "x-b", "element added"),
        ])?;
        let describe = [(lit_request()?, Ok(changes))].into_iter().collect();
        let responses = Responses { describe, ..responses(CONFIG)? };
        let round = run(update(&["lit"]), &responses, Verbosity::Normal);

        let report = reported(round).ok_or("not done")?;

        assert_eq!(
            report.lines,
            [
                "[pins]: 0 fetched, 1 already cached",
                "~ lit 3.0.0 -> 3.1.0",
                "major <x-a> attribute `size` removed",
                "minor <x-b> element added"
            ]
        );
        let (bytes, _) = report.files.get(Path::new("sofi.toml")).ok_or("not written")?;
        let text = String::from_utf8(bytes.clone())?;
        assert!(
            text.contains("lit = { version = \"3.1.0\", integrity = \"sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }"),
            "{text}"
        );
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
                name: "lit".parse::<PackageName>()?,
                why: elements::Error::NoElements { manifest: Manifest::File("m.json".into()) },
            }]
        );
        assert_eq!(report.files.len(), 1);
        Ok(())
    }
}
