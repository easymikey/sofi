//! `sofi audit`: what the registries warn of the packages the config
//! resolves to.

use std::path::PathBuf;

use crate::{
    advisory::Advisory,
    command::{Command, ProjectRoots},
    plan::{
        Plan, Project,
        answer::{Audited, Resolved},
    },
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
        crate::command::resolve_project(project, self, |read| ProjectRoots::load(read, drop))
            .audit() //                                          effect: advisories of every pin
            .report() //                                         pure:   Audited<Resolved<ProjectRoots>> -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// A line per advisory, and drift when there is one: nothing is written.
impl IntoReport for Audited<Resolved<ProjectRoots<()>>> {
    fn report(self, format: Format) -> Report {
        let code = "SOFI0411";
        let line = |advisory @ Advisory { package, id, title }: &Advisory| match format {
            Format::Text => format!("{advisory} (sofi explain {code})"),
            Format::Json => serde_json::json!({
                "kind": "advisory",
                "name": package.name.as_str(),
                "version": package.version,
                "id": id,
                "title": title,
                "code": code,
                "help": crate::diagnostics::help(code),
            })
            .to_string(),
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
    use crate::command::audit::*;
    use crate::{
        advisory::AdvisoryRecord,
        cli::{pending_requests, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Requests, Responses},
        file::{self, File},
        package_name::{PackageId, PackageName},
        range::Version,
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
            packument: [((lit, registry), Ok(packument.as_str().into()))].into_iter().collect(),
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
            packument: [(key, Ok(packument.as_str().into()))].into_iter().collect(),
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
                Requests::from([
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

        assert_eq!(text.lines, ["kit 1.0.0: GHSA-1 prototype pollution (sofi explain SOFI0411)"]);
        assert_eq!(text.status, ExitStatus::Failure);
        assert_eq!(json.status, ExitStatus::Failure);
        let record: serde_json::Value = serde_json::from_str(&json.lines.join("\n"))?;
        assert_eq!(
            record,
            serde_json::json!({
                "kind":"advisory", "name":"kit", "version":"1.0.0", "id":"GHSA-1",
                "title":"prototype pollution", "code":"SOFI0411", "help":crate::diagnostics::help("SOFI0411"),
            })
        );
        assert!(json.changes.is_empty());
        Ok(())
    }

    #[test]
    fn the_dependencies_of_a_path_library_are_audited() -> Fallible {
        let round = run(audit(Format::Text), &library_responses()?, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        assert_eq!(report.lines, ["lit 3.0.0: GHSA-2 xss (sofi explain SOFI0411)"]);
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
