//! `sofi pins`: the versions `[pins]` holds, read from the config alone.

use std::path::{Path, PathBuf};

use sofi_types::{package_name::PackageName, range::Version};

use crate::{
    command::{Command, read_document},
    error,
    file::Paths,
    plan::{Plan, Project, answer::Read},
    report::{Format, IntoReport, Report},
    resolve::PreferredVersions,
};

/// Lists the pinned versions of the config.
#[derive(Debug, Clone, clap::Args)]
pub struct Pins {
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the pins are printed: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Pins {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                      pure:   the flags
            .read() //                           effect: sofi.toml
            .try_map(PinListing::from_config) // pure:   text -> PinListing
            .report() //                         pure:   PinListing -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl Paths for Pins {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

/// The pins of a config, in the order of their names.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct PinListing {
    versions: PreferredVersions,
}

impl PinListing {
    /// The config file read: its pins, and nothing else of it.
    fn from_config(read: Read<Pins>) -> Result<Self, error::Error> {
        let (_, _, doc, _) = read_document(read)?;
        let versions = doc.stored_pins().versions();
        Ok(Self { versions })
    }
}

/// A line per pin; nothing is written.
impl IntoReport for PinListing {
    fn report(self, format: Format) -> Report {
        let line = |(name, version): (PackageName, Version)| match format {
            Format::Text => format!("{name} {version}"),
            Format::Json => serde_json::json!({
                "kind": "pin",
                "name": name.to_string(),
                "version": version.to_string(),
            })
            .to_string(),
        };
        Report { lines: self.versions.into_iter().map(line).collect(), ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::{Command, pins::Pins},
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        file::File,
        report::{ExitStatus, Format},
    };

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
lit = { version = \"3.0.0\", integrity = \"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";

    fn pins(format: Format) -> Pins {
        Pins { config: "sofi.toml".into(), format }
    }

    fn responses(file: File) -> Responses {
        Responses { read: sofi_toml_only([("sofi.toml".into(), Ok(file))]), ..Responses::default() }
    }

    fn found(text: &str) -> Responses {
        responses(File::Found {
            path: "sofi.toml".into(),
            bytes: text.as_bytes().to_vec(),
            mode: None,
        })
    }

    #[test]
    fn a_plan_asks_for_the_config_file_and_nothing_else() {
        let round = run(pins(Format::Text), &Responses::default(), Verbosity::Verbose);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                ]),
                2
            ))
        );
    }

    #[rstest]
    #[case::text(Format::Text, CONFIG, &["kit 1.0.0", "lit 3.0.0"])]
    #[case::json(
        Format::Json,
        CONFIG,
        &[
            r#"{"kind":"pin","name":"kit","version":"1.0.0"}"#,
            r#"{"kind":"pin","name":"lit","version":"3.0.0"}"#,
        ]
    )]
    #[case::none(Format::Text, "[dependencies]\n", &[])]
    fn a_pin_is_a_line_by_name_in_either_format_and_nothing_is_written(
        #[case] format: Format,
        #[case] config: &str,
        #[case] lines: &[&str],
    ) -> TestResult {
        let report = round_report(run(pins(format), &found(config), Verbosity::Normal));
        let report = report.ok_or("not done")?;
        assert_eq!(
            (report.lines, report.changes.is_empty(), report.status),
            (lines.iter().map(ToString::to_string).collect(), true, ExitStatus::Success)
        );
        Ok(())
    }

    #[test]
    fn a_config_that_is_not_there_fails() -> TestResult {
        let missing = responses(File::Missing { path: "sofi.toml".into() });
        let error = round_error(run(pins(Format::Text), &missing, Verbosity::Normal));
        let error = error.ok_or("did not fail")?;
        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot use the files of the project", "sofi.toml does not exist"]
        );
        Ok(())
    }

    #[rstest]
    #[case::text(Format::Text)]
    #[case::json(Format::Json)]
    fn the_format_of_the_command_is_the_flag(#[case] format: Format) {
        assert_eq!(Command::format(&pins(format)), format);
    }
}
