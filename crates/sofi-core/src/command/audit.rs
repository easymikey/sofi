//! `sofi audit`: what the registries warn of the packages the config
//! resolves to.

use std::path::PathBuf;

use crate::{
    advisory::Advisory,
    command::{Command, PathLibraries, ProjectRoots, add},
    config::{Config, ConfigDocument},
    error, file,
    plan::{
        Plan, Project,
        answer::{Audited, Read, Resolved},
    },
    range::Version,
    report::{ExitStatus, Format, IntoReport, Report},
};

/// Tells what the registries warn of each package the config resolves to.
#[derive(Debug, Clone, clap::Args)]
pub struct Audit {
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the advisories are printed
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Audit {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                      pure:   the flags
            .read() //                                           effect: sofi.toml
            .try_map(Audit::project_roots) //                    pure:   text -> Config and its path libraries
            .read() //                                           effect: the package.json of every path library
            .try_map(ProjectRoots::with_library_requirements) // pure:   every requirement the search starts from
            .resolve() //                                        effect: packuments of the pinned trees
            .audit() //                                          effect: advisories of every pin
            .report() //                                         pure:   Audited<Resolved<ProjectRoots>> -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl Audit {
    /// The config file read: its entries and its path libraries.
    fn project_roots(read: Read<Self>) -> Result<ProjectRoots<(), PathLibraries>, error::Error> {
        let (Self { config: asked, .. }, config_file, _, registries) = read.into_config_parts();
        let (path, text) = config_file.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let doc = ConfigDocument::parse(&path, &text).map_err(add::config_file_error)?;
        let config = Config::read(&path, &text, registries)
            .map_err(|problems| error::Error::Config { problems })?;
        Ok(ProjectRoots::new(config, PathLibraries::from_config(&doc)?, ()))
    }
}

/// An advisory as `--format json` prints it.
#[derive(serde::Serialize)]
struct Line<'a> {
    kind: &'static str,
    name: &'a str,
    version: &'a Version,
    id: &'a str,
    title: &'a str,
}

/// A line per advisory, and drift when there is one: nothing is written.
impl IntoReport for Audited<Resolved<ProjectRoots<()>>> {
    fn report(self, format: Format) -> Report {
        let line = |Advisory { package, id, title }: &Advisory| match format {
            Format::Text => format!("{} {}: {id} {title}", package.name, package.version),
            // A line of strings always serializes.
            Format::Json => serde_json::to_string(&Line {
                kind: "advisory",
                name: package.name.as_str(),
                version: &package.version,
                id,
                title,
            })
            .into_iter()
            .collect(),
        };
        let advisories = self.advisories();
        let status = match advisories {
            [] => ExitStatus::Success,
            [_, ..] => ExitStatus::Failure,
        };
        let lines: Vec<String> = advisories.iter().map(line).collect();
        Report { lines, status, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        advisory::AdvisoryRecord,
        cli::{pending_requests, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Responses, Wavefront},
        file::File,
        package_name::{PackageId, PackageName},
        registry_url::RegistryUrl,
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";

    const LIBRARY: &str = "[dependencies]
ui = { path = \"ui\", output = \"ui.rs\" }

[pins]
lit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const UI: &str = r#"{"dependencies":{"lit":"^3"}}"#;

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The responses of a project whose only entry is the folder `ui`, which
    /// asks for a `lit` at 3.0.0 with an advisory.
    fn library_responses() -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let packument = serde_json::json!({
            "versions": { "3.0.0": { "dist": { "tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" } } }
        })
        .to_string();
        let lit = "lit".parse::<PackageName>()?;
        let asked =
            (PackageId { name: lit.clone(), version: Version::parse("3.0.0")? }, registry.clone());
        let records = vec![AdvisoryRecord { id: "GHSA-2".into(), title: "xss".into() }];
        Ok(Responses {
            read: sofi_toml_only([found("sofi.toml", LIBRARY), found("ui/package.json", UI)]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((lit, registry), Ok(packument))].into_iter().collect(),
            advisories: [(asked, Ok(records))].into_iter().collect(),
            ..Responses::default()
        })
    }

    /// The responses of a project with a `kit` at 1.0.0, whose registry says `advisories`.
    fn responses(advisories: &[(&str, &str)]) -> Result<Responses, Box<dyn core::error::Error>> {
        let found =
            File::Found { path: "sofi.toml".into(), bytes: CONFIG.as_bytes().to_vec(), mode: None };
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let packument = serde_json::json!({
            "versions": { "1.0.0": { "dist": { "tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" } } }
        })
        .to_string();
        let key = ("kit".parse::<PackageName>()?, registry.clone());
        let asked = (
            PackageId { name: "kit".parse::<PackageName>()?, version: Version::parse("1.0.0")? },
            registry,
        );
        let records = advisories
            .iter()
            .map(|(id, title)| AdvisoryRecord { id: (*id).into(), title: (*title).into() })
            .collect();
        Ok(Responses {
            read: sofi_toml_only([("sofi.toml".into(), Ok(found))]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [(key, Ok(packument))].into_iter().collect(),
            advisories: [(asked, Ok(records))].into_iter().collect(),
            ..Responses::default()
        })
    }

    fn audit(format: Format) -> Audit {
        Audit { config: "sofi.toml".into(), format }
    }

    fn report(
        advisories: &[(&str, &str)],
        format: Format,
    ) -> Result<Report, Box<dyn core::error::Error>> {
        let round = run(audit(format), &responses(advisories)?, Verbosity::Normal);
        Ok(round_report(round).ok_or("not done")?)
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(audit(Format::Text), &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((
                Wavefront::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                0
            ))
        );
    }

    #[test]
    fn an_advisory_is_a_line_and_drift_in_either_format() -> Fallible {
        let text = report(&[("GHSA-1", "prototype pollution")], Format::Text)?;
        let json = report(&[("GHSA-1", "prototype pollution")], Format::Json)?;

        assert_eq!(text.lines, ["kit 1.0.0: GHSA-1 prototype pollution"]);
        assert_eq!(text.status, ExitStatus::Failure);
        assert_eq!(
            json.lines,
            [
                r#"{"kind":"advisory","name":"kit","version":"1.0.0","id":"GHSA-1","title":"prototype pollution"}"#
            ]
        );
        assert!(json.effects.is_empty());
        Ok(())
    }

    #[test]
    fn the_dependencies_of_a_path_library_are_audited() -> Fallible {
        let round = run(audit(Format::Text), &library_responses()?, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(report.lines, ["lit 3.0.0: GHSA-2 xss"]);
        Ok(())
    }

    #[test]
    fn no_advisory_is_clean_and_silent() -> Fallible {
        let report = report(&[], Format::Text)?;

        assert_eq!(report.lines, [""; 0]);
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }
}
