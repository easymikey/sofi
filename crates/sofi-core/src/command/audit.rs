//! `sofi audit`: what the registries warn of the packages the config
//! resolves to.

use std::path::{Path, PathBuf};

use crate::{
    advisory::Advisory,
    command::{Command, Libraries, Sought, add},
    config::{Config, SofiTomlMut},
    error,
    file::{self, Paths},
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
            .ready(self) //                                        pure:   the flags
            .read() //                                             effect: sofi.toml
            .try_map(Audit::parsed) //                             pure:   text -> Config and its path libraries
            .read() //                                             effect: the package.json of every path library
            .try_map(Sought::rooted) //                            pure:   every requirement the search starts from
            .resolve() //                                          effect: packuments of the pinned trees
            .audit() //                                            effect: advisories of every pin
            .report() //                                           pure:   Audited<Resolved<Sought>> -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl Paths for Audit {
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

impl Audit {
    /// The config file read: its entries and its path libraries.
    fn parsed(read: Read<Self>) -> Result<Sought<()>, error::Error> {
        let (Self { config: asked, .. }, files, registries) = read.into_registered();
        let missing = || file::Error::Missing { path: asked };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(add::whole_file)?;
        let config = Config::read(&path, &text, registries)
            .map_err(|problems| error::Error::Config { problems })?;
        Ok(Sought::new(config, Libraries::of(&doc)?, ()))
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
impl IntoReport for Audited<Resolved<Sought<()>>> {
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
        cli::{failed, reported, requested, run, sofi_toml_only},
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
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
        let packument = serde_json::json!({
            "versions": { "3.0.0": { "dist": { "tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" } } }
        })
        .to_string();
        let lit = "lit".parse::<PackageName>()?;
        let asked =
            (PackageId { name: lit.clone(), version: Version::parse("3.0.0")? }, registry.clone());
        Ok(Responses {
            read: sofi_toml_only([found("sofi.toml", LIBRARY), found("ui/package.json", UI)]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((lit, registry), Ok(packument))].into_iter().collect(),
            advisories: [(asked, Ok("GHSA-2 xss\n".to_owned()))].into_iter().collect(),
            ..Responses::default()
        })
    }

    /// The responses of a project with a `kit` at 1.0.0, whose registry says `advisories`.
    fn responses(advisories: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let found =
            File::Found { path: "sofi.toml".into(), bytes: CONFIG.as_bytes().to_vec(), mode: None };
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
        let packument = serde_json::json!({
            "versions": { "1.0.0": { "dist": { "tarball": "https://r/x.tgz", "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" } } }
        })
        .to_string();
        let key = ("kit".parse::<PackageName>()?, registry.clone());
        let asked = (
            PackageId { name: "kit".parse::<PackageName>()?, version: Version::parse("1.0.0")? },
            registry,
        );
        Ok(Responses {
            read: sofi_toml_only([("sofi.toml".into(), Ok(found))]),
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
    fn the_dependencies_of_a_path_library_are_audited() -> Fallible {
        let round = run(audit(Format::Text), &library_responses()?, Verbosity::Normal);

        let report = reported(round).ok_or("not done")?;

        assert_eq!(report.lines, ["lit 3.0.0: GHSA-2 xss"]);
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
