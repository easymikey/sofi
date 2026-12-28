//! `sofi update`: pins moved to the newest versions their ranges allow,
//! without rewriting a range.

use alloc::collections::BTreeSet;
use core::ops::ControlFlow;
use std::path::PathBuf;

use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::{Pin, PinDiff, Pins},
};

use crate::{
    command::{
        Command, LibraryRequirements, Lockfile, PathLibraries, ProjectRoots, ResolutionPolicy,
        diff, download_progress, prune::pin_change_json, read_document, resolve_project,
    },
    config::{self, Config, ConfigDocument, Section, displayed_value},
    elements::{Manifest, ManifestComparison, ManifestComparisons},
    error,
    fetch::{Package, Packages, TarballChangePolicy, pinned_packages},
    plan::{
        Plan, Project,
        answer::{ComparedManifests, Fetched, Read, Resolved},
    },
    report::{Format, IntoReport, Report, Warning::NotCompared},
    resolve::{self, Packuments, PreferredVersions, tree_of_wave},
};

/// Moves the pinned versions to the newest the ranges allow.
#[derive(Debug, Clone)]
pub struct Update {
    /// The packages to update, for example `@acme/ui-kit`; none updates every pin
    pub names: Vec<String>,
    /// The config file to write
    pub config: PathBuf,
    /// How pin and element changes are printed: `text`, or `json` for one object per line
    pub format: Format,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    pub accept_tarball_change: bool,
    /// The cache to fill; for tests.
    pub cache: Option<PathBuf>,
}

impl Command for Update {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        resolve_project(project, self, UpdateSelection::from_config)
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

/// Why the pins need an update or cannot be updated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The project needs a release that is not pinned.
    #[error("the dependencies need {0}, which is not pinned")]
    UnpinnedVersion(PackageId),
    /// A name that is no entry and no pin; it may be no package name either.
    #[error(
        "{} is not in {} or {} of {}",
        displayed_value(.name),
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

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::UnknownPackage { .. } => Details::coded("SOFI0911"),
            Self::UnpinnedVersion(_) => Details::registered("SOFI0912"),
        }
    }
}

/// The config, and the packages whose pins the search may move.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct UpdateSelection {
    doc: ConfigDocument,
    lockfile: Option<Lockfile>,
    /// The packages whose trees move; none moves every pin.
    names: BTreeSet<PackageName>,
    tarball_change_policy: TarballChangePolicy,
}

/// `names` as package names, each an entry or a pin of `doc`.
fn selected_packages(
    names: Vec<String>,
    doc: &ConfigDocument,
    pins: &Pins,
) -> Result<BTreeSet<PackageName>, Error> {
    names
        .into_iter()
        .map(|name| {
            name.as_str()
                .parse::<PackageName>()
                .ok()
                .filter(|parsed| pins.get(parsed).is_some() || doc.contains_dependency(&name))
                .ok_or_else(|| Error::UnknownPackage { name, path: doc.path().to_owned() })
        })
        .collect()
}

impl UpdateSelection {
    fn stored_pins(&self) -> &Pins {
        self.lockfile.as_ref().map(|lock| &lock.pins).unwrap_or_else(|| self.doc.stored_pins())
    }

    fn from_config(read: Read<Update>) -> Result<ProjectRoots<Self, PathLibraries>, error::Error> {
        let (Update { names, accept_tarball_change, .. }, _, doc, lockfile, registries) =
            read_document(read)?;
        let stored_pins =
            lockfile.as_ref().map(|lock| &lock.pins).unwrap_or_else(|| doc.stored_pins());
        let names = selected_packages(names, &doc, stored_pins)?;
        let (libraries, config) = PathLibraries::for_resolution(
            &doc,
            registries,
            None,
            lockfile.as_ref().map(|lock| &lock.pins),
        )?;
        let selection =
            Self { doc, lockfile, names, tarball_change_policy: accept_tarball_change.into() };
        Ok(ProjectRoots::new(config, libraries, selection))
    }
}

impl ResolutionPolicy for UpdateSelection {
    /// The pins outside the trees of the named packages, which are walked
    /// through the old pins; none when no package is named.
    fn preferred_versions_for_tree(
        &self,
        _config: &Config,
        libraries: &LibraryRequirements,
        packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        let pinned_versions = self.stored_pins().versions();
        // A path library has no release to walk. Its requirements are the first registry roots.
        let local_roots = libraries
            .by_entry
            .iter()
            .filter(|(entry, _)| self.names.contains(entry.as_str()))
            .flat_map(|(_, requirements)| requirements.iter().map(|(name, _)| name));
        let roots = self.names.iter().chain(local_roots).cloned().collect();
        let update_tree = tree_of_wave(&roots, &pinned_versions, packuments);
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
    fn from_resolution(
        resolved: Resolved<ProjectRoots<UpdateSelection>>,
    ) -> Result<Self, error::Error> {
        let (ProjectRoots { policy: selected, config, .. }, resolution) = resolved.into_parts();
        let pins = Pins::from(&resolution);
        let stored_pins = selected.stored_pins().clone();
        let UpdateSelection { doc, lockfile, tarball_change_policy, .. } = selected;
        let changes = tarball_change_policy.checked_changes(&stored_pins, &pins)?;
        let packages = pinned_packages(&pins, config.registries());
        // No pin changed: no version moved either, and nothing is written.
        let updated_entries = changes
            .iter()
            .filter_map(PinDiff::updated)
            .filter(|(name, ..)| doc.contains_dependency(name.as_str()))
            .map(|(name, from, to)| (name.clone(), from.clone(), to.clone()))
            .collect();
        let config_edit = match (changes.is_empty(), lockfile) {
            (true, _) => None,
            (false, Some(lock)) => Some((lock.path, config::format_lockfile(&lock.text, &pins)?)),
            (false, None) => Some(doc.with_pins(&pins).into_edit()),
        };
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
        let progress = download_progress(&fetched, &fetched.value().pins);
        Self { progress, ..fetched.into_value() }
    }
}

/// The changes of the cached `name` from the pin `old` to the pin `new`.
fn manifest_comparison(name: &PackageName, old: &Pin, new: &Pin) -> ManifestComparison {
    let cached = |pin: &Pin| {
        Manifest::Cached(Box::new((PackageId::from((name, pin)), pin.integrity.clone())))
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
        let elements = diffs
            .iter()
            .zip(&updated_entries)
            .filter_map(|(diff, (name, ..))| Some((name, diff.as_ref().ok()?)))
            .flat_map(|(name, diff)| diff.changes.iter().zip(core::iter::repeat(name)))
            .map(|(change, name)| match format {
                Format::Text => change.to_string(),
                Format::Json => diff::change_json(change, Some(name)),
            });
        let lines = pin_lines.into_iter().chain(elements).collect();
        let warnings = diffs
            .into_iter()
            .zip(updated_entries)
            .filter_map(|(diff, (name, ..))| diff.err().map(|why| NotCompared { name, why }))
            .collect();
        Report {
            lines,
            stderr,
            warnings,
            ..config_edit.map(|(path, text)| Report::config_edit(path, text)).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use core::str::from_utf8;
    use std::path::Path;

    use rstest::{fixture, rstest};
    use sofi_types::{
        diff::{Change, Magnitude},
        element::InvalidTagName,
        integrity::Integrity,
        package_name::{PackageId, PackageName},
        range::Version,
        registry_url::RegistryUrl,
    };

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::update::Update,
        elements::{self, Manifest, ManifestComparison, ManifestDiff},
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        fetch::{FetchOutcome, FetchStatus, Package, PackageKind, TarballChangePolicy},
        file::File,
        npmrc::{Registry, Tokens},
        report::{FileOp, Format, Report, Warning},
        secret::Text,
    };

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

    #[fixture]
    fn default_update() -> Update {
        update(&[])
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
        Registry::new(RegistryUrl::npmjs(), Tokens::default())
    }

    fn lit(version: &str, integrity: &str) -> TestResult<Package> {
        Ok(Package {
            id: PackageId {
                name: "lit".parse::<PackageName>()?,
                version: Version::parse(version)?,
            },
            registry: registry(),
            integrity: integrity.parse::<Integrity>()?,
        })
    }

    fn cached(version: &str, integrity: &str) -> TestResult<Manifest> {
        let id =
            PackageId { name: "lit".parse::<PackageName>()?, version: Version::parse(version)? };
        Ok(Manifest::Cached(Box::new((id, integrity.parse::<Integrity>()?))))
    }

    /// The manifest of lit 3.0.0 as the config pins it, and the one of 3.1.0.
    #[fixture]
    fn lit_comparison_fixture() -> ManifestComparison {
        ManifestComparison {
            after: cached(
                "3.1.0",
                "sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            )
            .unwrap(),
            before: Box::new(
                cached(
                    "3.0.0",
                    "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                )
                .unwrap(),
            ),
            selection: Box::default(),
        }
    }

    /// The answers of a project that pins lit 3.0.0 under `^3`, whose registry
    /// has 3.0.0 and 3.1.0, and whose cache has both.
    fn responses(config: &str) -> TestResult<Responses> {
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
            packument: [((name, registry()), Ok(LIT.into()))].into_iter().collect(),
            fetch,
            ..Responses::default()
        })
    }

    #[fixture]
    fn base_responses() -> Responses {
        responses(CONFIG).unwrap()
    }

    fn report_snapshot(report: &Report) -> String {
        let files = report
            .changes
            .ops()
            .iter()
            .filter_map(|(path, op)| match op {
                FileOp::Write { bytes, policy } => Some(format!(
                    "{path:?} {:?}\n{}",
                    policy.mode(),
                    from_utf8(bytes).unwrap_or_default()
                )),
                FileOp::Copy { .. } | FileOp::Remove { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n---\n{files}\n---\n{:?}", report.lines.join("\n"), report.status)
    }

    #[rstest]
    fn a_plan_asks_for_the_config_file_first(default_update: Update) {
        let round = run(default_update, &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                0
            ))
        );
    }

    #[rstest]
    #[case::unknown_name(&["nope"], &[], "nope is not in [dependencies] or [pins] of sofi.toml", "SOFI0911")]
    #[case::changed_tarball(
        &[],
        &[("sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==", "sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="), ("^3", "~3.0.0")],
        "the registry changed the tarball of lit@3.0.0", "SOFI0323"
    )]
    fn an_update_that_cannot_go_on_is_refused(
        #[case] names: &[&str],
        #[case] replacements: &[(&str, &str)],
        #[case] expected: &str,
        #[case] code: &str,
    ) -> TestResult {
        let config =
            replacements.iter().fold(CONFIG.to_owned(), |text, (from, to)| text.replace(from, to));
        let round = run(update(names), &responses(&config)?, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        assert_eq!(error.to_string(), expected);
        assert_eq!(crate::diagnostics::Diagnostic::code(&error).ok_or("missing code")?, code);
        Ok(())
    }

    #[rstest]
    fn a_config_file_that_is_not_there_is_refused(default_update: Update) -> TestResult {
        let missing = File::Missing { path: "sofi.toml".into() };
        let answers = Responses {
            read: sofi_toml_only([("sofi.toml".into(), Ok(missing))]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            ..Responses::default()
        };
        let round = run(default_update, &answers, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot use the files of the project", "sofi.toml does not exist"]
        );
        Ok(())
    }

    #[rstest]
    fn a_pin_that_fits_no_newer_version_writes_nothing(default_update: Update) -> TestResult {
        let tight = CONFIG.replace("^3", "~3.0.0");
        let round = run(default_update, &responses(&tight)?, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(report.lines, ["[pins]: 0 fetched, 1 already cached", "everything is current"]);
        assert!(report.changes.is_empty());
        Ok(())
    }

    const TREE_PACKAGES: [&str; 3] = ["lit", "icons", "other"];

    fn tree_packages(package: &Package) -> [Package; 3] {
        TREE_PACKAGES.map(|name| Package {
            id: PackageId { name: name.parse().unwrap(), version: package.id.version.clone() },
            registry: package.registry.clone(),
            integrity: package.integrity.clone(),
        })
    }

    fn local_manifest(
        name: &str,
        dependency: &str,
    ) -> (std::path::PathBuf, Result<File, crate::file::Error>) {
        let path = Path::new(name).join("package.json");
        let bytes =
            format!(r#"{{"name":"{name}","dependencies":{{"{dependency}":"^3"}}}}"#).into_bytes();
        (path.clone(), Ok(File::Found { path, bytes, mode: None }))
    }

    #[test]
    fn update_path_tree_moves_direct_and_transitive_pins_but_not_siblings() {
        let original = TREE_PACKAGES.map(|name| format!(
            "{name} = {{ version = '3.0.0', integrity = 'sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==' }}"
        )).join("\n");
        let config = format!(
            "[dependencies]\nui = {{ path = 'ui' }}\ndialog = {{ path = 'dialog' }}\nother = '^3'\n[pins]\n{original}\n"
        );
        let answers = responses(&config).unwrap();
        let read = answers
            .read
            .into_iter()
            .chain([local_manifest("ui", "lit"), local_manifest("dialog", "other")])
            .collect();
        let mut lit: serde_json::Value = serde_json::from_str(LIT).unwrap();
        lit["versions"]["3.0.0"]["dependencies"] = serde_json::json!({"icons": "^3"});
        lit["versions"]["3.1.0"]["dependencies"] = serde_json::json!({"icons": "^3"});
        let lit = lit.to_string();
        let packument = [("lit", lit.as_str()), ("icons", LIT), ("other", LIT)]
            .into_iter()
            .map(|(name, body)| ((name.parse().unwrap(), registry()), Ok(body.into())))
            .collect();
        let outcome = FetchOutcome { status: FetchStatus::Cached, kind: PackageKind::Script };
        let fetch = answers
            .fetch
            .keys()
            .flat_map(|(package, _)| tree_packages(package))
            .map(|package| ((package, TarballChangePolicy::Refuse), Ok(outcome)))
            .collect();
        let answers = Responses { read, packument, fetch, ..answers };

        let report = round_report(run(update(&["ui"]), &answers, Verbosity::Normal)).unwrap();
        insta::assert_snapshot!(
            "update_path_tree_moves_only_target_pins",
            report_snapshot(&report)
        );
    }

    #[rstest]
    fn guarantee_update_records_a_new_build_without_a_digest_change(default_update: Update) {
        const DIGEST: &str = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
        let config = CONFIG.replace("3.0.0", "3.0.0+old").replace("^3", "~3.0.0");
        let package = lit("3.0.0+new", DIGEST).unwrap();
        let release = LIT.replace("3.0.0", "3.0.0+new");
        let comparison = ManifestComparison {
            before: Box::new(cached("3.0.0+old", DIGEST).unwrap()),
            after: cached("3.0.0+new", DIGEST).unwrap(),
            selection: Box::default(),
        };
        let answers = Responses {
            packument: [((package.id.name.clone(), registry()), Ok(release.as_str().into()))]
                .into(),
            fetch: [(
                (package, TarballChangePolicy::Refuse),
                Ok(FetchOutcome { status: FetchStatus::Cached, kind: PackageKind::Library }),
            )]
            .into(),
            manifest_diffs: [(comparison, Ok(manifest_diff(&[]).unwrap()))].into(),
            ..responses(&config).unwrap()
        };
        let report = round_report(run(default_update, &answers, Verbosity::Normal)).unwrap();
        let written = report.changes.written_bytes(Path::new("sofi.toml"));
        assert_eq!(written, Some(config.replace("+old", "+new").as_bytes()));
        assert_eq!(report.lines.last().unwrap(), "~ lit 3.0.0+old -> 3.0.0+new");
    }

    #[rstest]
    fn guarantee_update_refuses_a_repack_even_across_builds(default_update: Update) {
        let config = CONFIG.replace("3.0.0", "3.1.0+old");
        let answers = responses(&config).unwrap();
        let error = round_error(run(default_update, &answers, Verbosity::Normal)).unwrap();
        assert_eq!(crate::diagnostics::Diagnostic::code(&error), Some("SOFI0323"));
    }

    #[rstest]
    fn an_updated_pin_is_written_and_its_element_changes_listed(
        lit_comparison_fixture: ManifestComparison,
        base_responses: Responses,
    ) -> TestResult {
        let changes = manifest_diff(&[
            (Magnitude::Major, "x-a", "attribute `size` removed"),
            (Magnitude::Minor, "x-b", "element added"),
        ])?;
        let manifest_diffs = [(lit_comparison_fixture, Ok(changes))].into_iter().collect();
        let answers = Responses { manifest_diffs, ..base_responses };
        let round = run(update(&["lit"]), &answers, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        insta::assert_snapshot!("update_writes_pin_and_element_changes", report_snapshot(&report));
        Ok(())
    }

    #[rstest]
    fn elements_that_cannot_be_compared_are_a_warning_block_not_a_failure(
        default_update: Update,
        lit_comparison_fixture: ManifestComparison,
        base_responses: Responses,
    ) -> TestResult {
        let none = Err(elements::Error::NoElements { manifest: Manifest::File("m.json".into()) });
        let manifest_diffs = [(lit_comparison_fixture, none)].into_iter().collect();
        let answers = Responses { manifest_diffs, ..base_responses };
        let round = run(default_update, &answers, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(report.lines, ["[pins]: 0 fetched, 1 already cached", "~ lit 3.0.0 -> 3.1.0"]);
        assert_eq!(
            report.warnings,
            [Warning::NotCompared {
                name: "lit".parse::<PackageName>()?,
                why: elements::Error::NoElements { manifest: Manifest::File("m.json".into()) },
            }]
        );
        assert_eq!(report.changes.len(), 1);
        Ok(())
    }

    #[rstest]
    fn cargo_toml_without_inline_pins_updates_sofi_lock_only(
        default_update: Update,
        lit_comparison_fixture: ManifestComparison,
        base_responses: Responses,
    ) -> TestResult {
        let cargo = "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n";
        let lock = "# lock\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let manifest_diffs = [(
            lit_comparison_fixture,
            Err(elements::Error::NoElements { manifest: Manifest::File("m.json".into()) }),
        )]
        .into_iter()
        .collect();
        let answers = Responses {
            read: [
                ("sofi.toml".into(), Ok(File::Missing { path: "sofi.toml".into() })),
                (
                    "Cargo.toml".into(),
                    Ok(File::Found {
                        path: "Cargo.toml".into(),
                        bytes: cargo.as_bytes().to_vec(),
                        mode: None,
                    }),
                ),
                (
                    "sofi.lock".into(),
                    Ok(File::Found {
                        path: "sofi.lock".into(),
                        bytes: lock.as_bytes().to_vec(),
                        mode: None,
                    }),
                ),
            ]
            .into(),
            manifest_diffs,
            ..base_responses
        };
        let report =
            round_report(run(default_update, &answers, Verbosity::Normal)).ok_or("not done")?;
        assert!(report.changes.written_bytes(Path::new("Cargo.toml")).is_none());
        let written =
            from_utf8(report.changes.written_bytes(Path::new("sofi.lock")).ok_or("no lockfile")?)?;
        assert!(written.starts_with("# lock\n[pins]\n"));
        assert!(written.contains("3.1.0"));
        Ok(())
    }
}
