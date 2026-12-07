//! `sofi update`: pins moved to the newest versions their ranges allow,
//! without rewriting a range.

use alloc::collections::BTreeSet;
use core::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, LibraryRequirements, PathLibraries, add, diff, prune::pin_change_json},
    config::{Config, ConfigDocument, Section},
    elements::{Manifest, ManifestComparison, ManifestComparisons},
    error,
    fetch::{self, Package, Packages, TarballChangePolicy},
    file::{self, Paths},
    npmrc::Registries,
    package_name::{PackageId, PackageName},
    pin::{Pin, PinDiff, Pins},
    plan::{
        Plan, Project, Resolvable,
        answer::{ComparedManifests, Fetched, Read, Resolved},
    },
    report::{Format, IntoReport, Report, Warning},
    resolve::{self, Packuments, PreferredVersions, Requirements, tree_of_wave},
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
            .ready(self) //                                         pure:   the flags
            .read() //                                              effect: sofi.toml
            .try_map(UpdateSelection::from_config) //               pure:   validate the selected names and retain the stored pins
            .read() //                                              effect: the package.json of every path library
            .try_map(UpdateSelection::with_library_requirements) // pure:   every requirement the search starts from
            .resolve() //                                           effect: packuments of the trees
            .try_map(PinUpdate::from_resolution) //                 pure:   the search -> the new pins, and what moved
            .fetch() //                                             effect: tarballs into the cache
            .map(PinUpdate::with_fetch_progress) //                 pure:   Fetched<PinUpdate> -> PinUpdate
            .compare_manifests() //                                 effect: old and new elements of the entries that moved
            .report() //                                            pure:   ComparedManifests<PinUpdate> -> Report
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

/// The config, and the packages whose pins the search may move.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct UpdateSelection<L = LibraryRequirements> {
    path: PathBuf,
    doc: ConfigDocument,
    config: Config,
    /// The pins as the file has them.
    stored_pins: Pins,
    /// The packages whose trees move; none moves every pin.
    names: BTreeSet<PackageName>,
    /// The path libraries, whose dependencies the search needs too.
    libraries: L,
    tarball_change_policy: TarballChangePolicy,
}

/// `names` as package names, each an entry or a pin of `doc`.
fn selected_packages(
    names: Vec<String>,
    doc: &ConfigDocument,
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

impl UpdateSelection<PathLibraries> {
    /// The config file read: the names must be in it.
    fn from_config(read: Read<Update>) -> Result<Self, error::Error> {
        let (Update { names, config, accept_tarball_change, .. }, config_file, _, registries) =
            read.into_config_parts();
        let (path, text) = config_file
            .ok_or_else(|| file::Error::Missing { path: config.clone() })?
            .into_text()?;
        let doc = ConfigDocument::parse(&path, &text).map_err(add::config_file_error)?;
        let names = selected_packages(names, &doc, &path)?;
        let libraries = PathLibraries::from_config(&doc)?;
        Ok(Self {
            config: add::config_of(&path, &doc, registries)?,
            stored_pins: doc.pins(),
            path,
            doc,
            names,
            libraries,
            tarball_change_policy: TarballChangePolicy::from(accept_tarball_change),
        })
    }

    /// The package.json of the path libraries read: their dependencies join the requirements.
    fn with_library_requirements(read: Read<Self>) -> Result<UpdateSelection, error::Error> {
        let (selected, files) = read.into_parts();
        Ok(UpdateSelection {
            libraries: selected.libraries.with_package_files(files)?,
            path: selected.path,
            doc: selected.doc,
            config: selected.config,
            stored_pins: selected.stored_pins,
            names: selected.names,
            tarball_change_policy: selected.tarball_change_policy,
        })
    }
}

impl Paths for UpdateSelection<PathLibraries> {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

impl Resolvable for UpdateSelection<LibraryRequirements> {
    fn preferred_versions(&self) -> PreferredVersions {
        self.config.preferred_versions().clone()
    }

    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, &[])
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }

    /// The pins outside the trees of the named packages, which are walked
    /// through the old pins; none when no package is named.
    fn preferred_versions_for_tree(
        &self,
        packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        let pinned_versions = self.stored_pins.versions();
        let update_tree = tree_of_wave(&self.names, &pinned_versions, packuments);
        let keep_others = |tree| versions_outside_update(&self.names, pinned_versions, &tree);
        update_tree.map_break(|result| result.map(keep_others))
    }
}

/// Returns the pinned versions outside the selected update tree. An empty selection updates every package.
fn versions_outside_update(
    selected_packages: &BTreeSet<PackageName>,
    pinned_versions: PreferredVersions,
    update_tree: &BTreeSet<PackageName>,
) -> PreferredVersions {
    pinned_versions
        .into_iter()
        .filter(|(name, _)| !selected_packages.is_empty() && !update_tree.contains(name))
        .collect()
}

/// The new pins, what moved, and what is to be written.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct PinUpdate {
    /// The config file and its new text; none when no pin changed.
    config_edit: Option<(PathBuf, String)>,
    pins: Pins,
    packages: Vec<Package>,
    /// The entries whose version moved, with the old and the new pin.
    updated_entries: Vec<(PackageName, Pin, Pin)>,
    changes: Vec<PinDiff>,
    progress: Vec<String>,
    tarball_change_policy: TarballChangePolicy,
}

impl PinUpdate {
    /// The search done: a pin whose tarball changed stops it unless accepted.
    fn from_resolution(resolved: Resolved<UpdateSelection>) -> Result<Self, fetch::Error> {
        let (selected, resolution) = resolved.into_parts();
        let pins = Pins::from(&resolution);
        let UpdateSelection { path, doc, stored_pins, tarball_change_policy, .. } = selected;
        let changes: Vec<PinDiff> = stored_pins
            .diff(&pins)
            .map(|change| tarball_change_policy.allow(change))
            .collect::<Result<_, _>>()?;
        let packages = add::packages(&pins, selected.config.registries());
        // No pin changed: no version moved either, and nothing is written.
        let entries = doc.names();
        let updated_entries = changes
            .iter()
            .filter_map(PinDiff::updated)
            .filter(|(name, ..)| entries.iter().any(|entry| entry == name.as_str()))
            .map(|(name, from, to)| (name.clone(), from.clone(), to.clone()))
            .collect();
        let config_edit = (!changes.is_empty()).then(|| (path, doc.with_pins(&pins).text()));
        Ok(Self {
            config_edit,
            pins,
            packages,
            updated_entries,
            changes,
            progress: Vec::new(),
            tarball_change_policy,
        })
    }

    /// The packages are in the cache: what was downloaded is said first.
    fn with_fetch_progress(fetched: Fetched<Self>) -> Self {
        let progress = add::fetch_progress(&fetched, &fetched.value().pins);
        Self { progress, ..fetched.into_value() }
    }
}

/// The changes of the cached `name` from the pin `old` to the pin `new`.
fn manifest_comparison(name: &PackageName, old: &Pin, new: &Pin) -> ManifestComparison {
    let cached = |Pin { version, integrity }: &Pin| {
        let id = PackageId { name: name.clone(), version: version.clone() };
        Manifest::Cached(Box::new((id, integrity.clone())))
    };
    ManifestComparison {
        after: cached(new),
        before: Box::new(cached(old)),
        selection: Box::default(),
    }
}

impl Packages for PinUpdate {
    fn packages(&self) -> Vec<Package> {
        self.packages.clone()
    }

    fn tarball_change_policy(&self) -> TarballChangePolicy {
        self.tarball_change_policy
    }
}

impl ManifestComparisons for PinUpdate {
    fn comparisons(&self) -> Vec<ManifestComparison> {
        self.updated_entries
            .iter()
            .map(|(name, old, new)| manifest_comparison(name, old, new))
            .collect()
    }
}

impl IntoReport for ComparedManifests<PinUpdate> {
    fn report(self, format: Format) -> Report {
        let (PinUpdate { config_edit, changes, progress, updated_entries, .. }, diffs) =
            self.into_parts();
        let (pin_lines, stderr) = match format {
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
        let compared = diffs.iter().zip(&updated_entries);
        let elements = compared
            .clone()
            .filter_map(|(diff, (name, ..))| Some((name, diff.as_ref().ok()?)))
            .flat_map(|(name, diff)| diff.changes.iter().zip(core::iter::repeat(name)))
            .map(|(change, name)| match format {
                Format::Text => change.to_string(),
                Format::Json => diff::change_json(change, Some(name)),
            });
        let warnings = compared
            .filter_map(|(diff, (name, ..))| Some((name, diff.as_ref().err()?)))
            .map(|(name, why)| Warning::NotCompared { name: name.clone(), why: why.clone() });
        Report {
            lines: pin_lines.into_iter().chain(elements).collect(),
            stderr,
            warnings: warnings.collect(),
            ..config_edit.map(|(path, text)| Report::config_edit(path, text)).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{self, ManifestDiff};
    use crate::fetch::FetchStatus;
    use crate::range::Version;
    use crate::{
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        elements::{Change, InvalidTagName, Magnitude},
        event::Verbosity,
        exchange::{self, Registry, Responses, Wavefront},
        fetch::{FetchOutcome, PackageKind},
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

    fn manifest_diff(changes: &[(Magnitude, &str, &str)]) -> Result<ManifestDiff, InvalidTagName> {
        Ok(ManifestDiff {
            after: Manifest::File("m.json".into()),
            changes: changes.iter().map(change).collect::<Result<_, _>>()?,
            kept: elements::Kept::Elements,
        })
    }

    fn registry() -> Registry {
        Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default())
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
    fn lit_comparison() -> Result<ManifestComparison, Box<dyn core::error::Error>> {
        Ok(ManifestComparison {
            after: cached(
                "3.1.0",
                "sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            )?,
            before: Box::new(cached(
                "3.0.0",
                "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            )?),
            selection: Box::default(),
        })
    }

    /// The answers of a project that pins lit 3.0.0 under `^3`, whose registry
    /// has 3.0.0 and 3.1.0, and whose cache has both.
    fn responses(config: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let name = "lit".parse::<PackageName>()?;
        let outcome = FetchOutcome { status: FetchStatus::Cached, kind: PackageKind::Library };
        let entry = |package| ((package, TarballChangePolicy::Refuse), Ok(outcome));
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
        assert_eq!(
            pending_requests(round),
            Some((
                Wavefront::from([
                    exchange::Request::Read("Cargo.toml".into()),
                    exchange::Request::Read("sofi.toml".into()),
                    exchange::Request::Npmrc("".into()),
                ]),
                0
            ))
        );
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

        let error = round_error(round).ok_or("did not fail")?;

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

        let error = round_error(round).ok_or("did not fail")?;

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

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(report.lines, ["[pins]: 0 fetched, 1 already cached", "everything is current"]);
        assert!(report.effects.is_empty());
        Ok(())
    }

    #[test]
    fn an_updated_pin_is_written_and_its_element_changes_listed() -> Fallible {
        let changes = manifest_diff(&[
            (Magnitude::Major, "x-a", "attribute `size` removed"),
            (Magnitude::Minor, "x-b", "element added"),
        ])?;
        let manifest_diffs = [(lit_comparison()?, Ok(changes))].into_iter().collect();
        let responses = Responses { manifest_diffs, ..responses(CONFIG)? };
        let round = run(update(&["lit"]), &responses, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(
            report.lines,
            [
                "[pins]: 0 fetched, 1 already cached",
                "~ lit 3.0.0 -> 3.1.0",
                "major <x-a> attribute `size` removed",
                "minor <x-b> element added"
            ]
        );
        let bytes = report.effects.written_bytes(Path::new("sofi.toml")).ok_or("not written")?;
        let text = String::from_utf8(bytes.to_vec())?;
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
        let manifest_diffs = [(lit_comparison()?, none)].into_iter().collect();
        let responses = Responses { manifest_diffs, ..responses(CONFIG)? };
        let round = run(update(&[]), &responses, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(report.lines, ["[pins]: 0 fetched, 1 already cached", "~ lit 3.0.0 -> 3.1.0"]);
        assert_eq!(
            report.warnings,
            [Warning::NotCompared {
                name: "lit".parse::<PackageName>()?,
                why: elements::Error::NoElements { manifest: Manifest::File("m.json".into()) },
            }]
        );
        assert_eq!(report.effects.len(), 1);
        Ok(())
    }
}
