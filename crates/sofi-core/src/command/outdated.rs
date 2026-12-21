//! `sofi outdated`: each registry entry of the config file, its pin, and the
//! newest version the registry offers.

use std::path::{Path, PathBuf};

use sofi_types::{
    package_name::PackageName,
    range::{ParseError, Range, Version},
};

use crate::{
    command::Command,
    config::{Config, Section},
    diagnostics,
    npmrc::Registries,
    plan::{Plan, Project, Resolvable, answer::Resolved},
    report::{Format, IntoReport, Report},
    resolve::{PreferredVersions, Requester, Requirement, Requirements, Resolution},
};

/// Tells where each pin stands against the newest version offered.
#[derive(Debug, Clone, clap::Args)]
pub struct Outdated {
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the entries are printed
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Outdated {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let path = self.config;
        project
            .config(&path) //                                                effect: sofi.toml
            .try_map(|config| LatestVersions::from_config(config, &path)) // pure:   the config has entries
            .resolve() //                                                    effect: packuments of the newest trees
            .map(VersionReport::from_resolution) //                          pure:   Resolved<LatestVersions> -> VersionReport
            .report() //                                                     pure:   VersionReport -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why nothing can be said to be outdated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file has no entry that a registry serves.
    #[error("{} has no registry entries under {}", path.display(), Section::Dependencies.in_file(path))]
    #[diagnostic(code(SOFI0908), help("{}", diagnostics::native_help(self)))]
    NoEntries {
        /// The config file.
        path: PathBuf,
    },
    /// The range that asks for any version cannot be read.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Range(#[from] ParseError),
}

/// A config that has registry entries, to be searched for the newest version of each.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct LatestVersions {
    config: Config,
    /// Any version: the search takes the `latest` tag, else the highest.
    any_version: Range,
}

impl LatestVersions {
    fn from_config(config: Config, path: &Path) -> Result<Self, Error> {
        let any_version = "*".parse::<Range>()?;
        (!config.requirements().is_empty())
            .then(|| Self { config, any_version })
            .ok_or_else(|| Error::NoEntries { path: path.to_owned() })
    }
}

impl Resolvable for LatestVersions {
    /// The entries asked for any version, whatever range the file gives them.
    fn requirements(&self) -> Requirements {
        let any_version = Requirement { range: self.any_version.clone(), by: Requester::Project };
        self.config
            .requirements()
            .iter()
            .map(|(name, _)| (name.clone(), any_version.clone()))
            .collect()
    }

    /// No pin is kept: the newest version is wanted, not the pinned one.
    fn preferred_versions(&self) -> PreferredVersions {
        PreferredVersions::new()
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}

/// Where the pin of an entry stands against the newest version offered.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionStatus {
    Current { pinned: Version },
    Behind { pinned: Version, newest: Version },
    Unpinned { newest: Version },
}

impl VersionStatus {
    /// The standing of entry `name`, if the search found a version for it.
    fn compare(
        name: &PackageName,
        pinned_versions: &PreferredVersions,
        resolution: &Resolution,
    ) -> Option<Self> {
        let newest = resolution.get(name)?.version.clone();
        Some(match pinned_versions.get(name) {
            Some(pinned) if *pinned >= newest => Self::Current { pinned: pinned.clone() },
            Some(pinned) => Self::Behind { pinned: pinned.clone(), newest },
            None => Self::Unpinned { newest },
        })
    }

    fn text(&self, name: &PackageName) -> String {
        match self {
            Self::Current { pinned } => format!("{name} {pinned} up to date"),
            Self::Behind { pinned, newest } => format!("{name} {pinned} -> {newest}"),
            Self::Unpinned { newest } => format!("{name} not pinned, newest {newest}"),
        }
    }

    /// The same four keys in each line, `pinned` being `null` without a pin.
    fn json(&self, name: &PackageName) -> String {
        let (kind, pinned, newest) = self.json_fields();
        serde_json::json!({ "kind": kind, "name": name.as_str(), "pinned": pinned, "newest": newest })
            .to_string()
    }

    /// The `kind` of its JSON line, the pin and the newest version.
    const fn json_fields(&self) -> (&'static str, Option<&Version>, &Version) {
        match self {
            Self::Current { pinned } => ("current", Some(pinned), pinned),
            Self::Behind { pinned, newest } => ("outdated", Some(pinned), newest),
            Self::Unpinned { newest } => ("unpinned", None, newest),
        }
    }
}

/// Everything `sofi outdated` says: a standing per registry entry.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct VersionReport {
    entries: Vec<(PackageName, VersionStatus)>,
}

impl VersionReport {
    /// The pins are those of the config file, not those the search picked.
    fn from_resolution(resolved: Resolved<LatestVersions>) -> Self {
        let (LatestVersions { config, .. }, resolution) = resolved.into_parts();
        let pinned_versions = config.preferred_versions();
        let status = |name| VersionStatus::compare(name, pinned_versions, &resolution);
        let entries = config
            .requirements()
            .iter()
            .filter_map(|(name, _)| Some((name.clone(), status(name)?)))
            .collect();
        Self { entries }
    }
}

impl IntoReport for VersionReport {
    fn report(self, format: Format) -> Report {
        let line = |(name, status): &(PackageName, VersionStatus)| match format {
            Format::Text => status.text(name),
            Format::Json => status.json(name),
        };
        Report { lines: self.entries.iter().map(line).collect(), ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi_types::{package_name::PackageName, range::ParseError, registry_url::RegistryUrl};

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::outdated::{Error, Outdated},
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        file::File,
        npmrc::{Registry, Tokens},
        report::{ExitStatus, Format},
        secret::Text,
    };

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
lit = { version = \"^3\", output = \"lit.rs\" }
new = { version = \"^1\", output = \"new.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.3.1\", integrity = \"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";

    /// The packument of a package with `versions`, each a release with no dependency.
    fn packument(versions: &[&str]) -> String {
        let release = serde_json::json!({
            "dist": { "tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" }
        });
        let releases: serde_json::Map<String, serde_json::Value> =
            versions.iter().map(|version| ((*version).to_owned(), release.clone())).collect();
        serde_json::json!({ "versions": releases }).to_string()
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc`; `kit` has a 2.0.0, `lit` is at its newest and `new` has a 4.0.0.
    fn responses(config: &str) -> TestResult<Responses> {
        let found =
            File::Found { path: "sofi.toml".into(), bytes: config.as_bytes().to_vec(), mode: None };
        let registry = Registry::new(RegistryUrl::npmjs(), Tokens::default());
        let key = |name: &str| name.parse::<PackageName>().map(|name| (name, registry.clone()));
        let packument =
            [("kit", &["1.0.0", "2.0.0"][..]), ("lit", &["3.3.1"]), ("new", &["4.0.0"])]
                .into_iter()
                .map(|(name, versions)| Ok((key(name)?, Ok(packument(versions).as_str().into()))))
                .collect::<Result<_, ParseError>>()?;
        Ok(Responses {
            read: sofi_toml_only([("sofi.toml".into(), Ok(found))]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument,
            ..Responses::default()
        })
    }

    fn outdated(format: Format) -> Outdated {
        Outdated { config: "sofi.toml".into(), format }
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(outdated(Format::Text), &Responses::default(), Verbosity::Normal);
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
    #[case::text(
        Format::Text,
        CONFIG,
        &["kit 1.0.0 -> 2.0.0", "lit 3.3.1 up to date", "new not pinned, newest 4.0.0"]
    )]
    #[case::json(
        Format::Json,
        CONFIG,
        &[
            r#"{"kind":"outdated","name":"kit","pinned":"1.0.0","newest":"2.0.0"}"#,
            r#"{"kind":"current","name":"lit","pinned":"3.3.1","newest":"3.3.1"}"#,
            r#"{"kind":"unpinned","name":"new","pinned":null,"newest":"4.0.0"}"#,
        ]
    )]
    fn each_registry_entry_reports_its_pin_and_the_newest_version(
        #[case] format: Format,
        #[case] config: &str,
        #[case] expected: &[&str],
    ) -> TestResult {
        let round = run(outdated(format), &responses(config)?, Verbosity::Normal);
        let report = round_report(round).ok_or("not done")?;
        assert_eq!(
            (report.lines, report.changes.is_empty(), report.status),
            (
                expected.iter().map(|l| (*l).to_owned()).collect::<Vec<_>>(),
                true,
                ExitStatus::Success
            )
        );
        Ok(())
    }

    #[test]
    fn a_pin_ahead_of_the_newest_version_is_current() -> TestResult {
        let ahead = CONFIG.replace("3.3.1", "3.4.0");
        let round = run(outdated(Format::Text), &responses(&ahead)?, Verbosity::Normal);
        let report = round_report(round).ok_or("not done")?;
        assert_eq!(report.lines.get(1).map(String::as_str), Some("lit 3.4.0 up to date"));
        Ok(())
    }

    #[test]
    fn a_config_without_entries_is_refused_with_the_way_to_add_one() -> TestResult {
        let library = "[dependencies]\nui = { path = \"ui\", output = \"ui.rs\" }\n";
        let round = run(outdated(Format::Text), &responses(library)?, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            [
                "cannot say what is outdated",
                "sofi.toml has no registry entries under [dependencies]"
            ]
        );
        let none = Error::NoEntries { path: "sofi.toml".into() };
        let help = miette::Diagnostic::help(&none).map(|help| help.to_string());
        assert_eq!(help, Some("run sofi add <package> to add a library".to_owned()));
        Ok(())
    }
}
