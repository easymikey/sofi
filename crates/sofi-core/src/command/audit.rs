//! `sofi audit`: what the registries warn of the packages the config
//! resolves to.

use std::path::PathBuf;

use crate::{
    command::Command,
    config::Config,
    plan::{
        Plan, Project,
        answer::{Audited, Resolved},
    },
    range::Version,
    registry::advisory::Advisory,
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
        let path = self.config;
        project
            .config(&path) //                                      effect: sofi.toml
            .resolve() //                                          effect: packuments of the pinned trees
            .audit() //                                            effect: advisories of every pin
            .report() //                                           pure:   Audited<Resolved<Config>> -> Report
    }

    fn format(&self) -> Format {
        self.format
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
impl IntoReport for Audited<Resolved<Config>> {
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
        let lines: Vec<String> = self.advisories().iter().map(line).collect();
        let status = lines.first().map(|_| ExitStatus::Failure).unwrap_or(ExitStatus::Success);
        Report { lines, status, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{failed, reported, requested, run},
        event::Verbosity,
        exchange::{Registry, Request, Responses},
        file::File,
        package_name::{PackageId, PackageName},
        registry_url::RegistryUrl,
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-aw==\" }
";

    /// The responses of a project with a `kit` at 1.0.0, whose registry says `advisories`.
    fn responses(advisories: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let found =
            File::Found { path: "sofi.toml".into(), bytes: CONFIG.as_bytes().to_vec(), mode: None };
        let registry = Registry { url: RegistryUrl::npmjs(), token: None };
        let packument = serde_json::json!({
            "versions": { "1.0.0": { "dist": { "tarball": "https://r/x.tgz", "integrity": "sha512-eA==" } } }
        })
        .to_string();
        let key = ("kit".parse::<PackageName>()?, registry.clone());
        let asked = (
            PackageId { name: "kit".parse::<PackageName>()?, version: Version::parse("1.0.0")? },
            registry,
        );
        Ok(Responses {
            read: [("sofi.toml".into(), Ok(found))].into_iter().collect(),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [(key, Ok(packument))].into_iter().collect(),
            advisories: [(asked, Ok(advisories.to_owned()))].into_iter().collect(),
            ..Responses::default()
        })
    }

    fn audit(format: Format) -> Audit {
        Audit { config: "sofi.toml".into(), format }
    }

    fn report(advisories: &str, format: Format) -> Result<Report, Box<dyn core::error::Error>> {
        let round = run(audit(format), &responses(advisories)?, Verbosity::Normal);
        Ok(reported(round).ok_or("not done")?)
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(audit(Format::Text), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 0)));
    }

    #[test]
    fn an_advisory_is_a_line_and_drift_in_either_format() -> Fallible {
        let text = report("GHSA-1 prototype pollution\n", Format::Text)?;
        let json = report("GHSA-1 prototype pollution\n", Format::Json)?;

        assert_eq!(text.lines, ["kit 1.0.0: GHSA-1 prototype pollution"]);
        assert_eq!(text.status, ExitStatus::Failure);
        assert_eq!(
            json.lines,
            [
                r#"{"kind":"advisory","name":"kit","version":"1.0.0","id":"GHSA-1","title":"prototype pollution"}"#
            ]
        );
        assert!(json.files.is_empty());
        Ok(())
    }

    #[test]
    fn no_advisory_is_clean_and_silent() -> Fallible {
        let report = report("", Format::Text)?;

        assert_eq!(report.lines, [""; 0]);
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }

    #[test]
    fn a_line_without_a_title_is_refused_by_name() -> Fallible {
        let round = run(audit(Format::Text), &responses("GHSA-1\n")?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            [
                "cannot audit the packages",
                "`GHSA-1` is not an advisory of kit@1.0.0: an id, a space, a title"
            ]
        );
        Ok(())
    }
}
