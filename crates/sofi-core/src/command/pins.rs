//! `sofi pins`: offline listing of pinned versions.

use std::path::{Path, PathBuf};

use sofi_types::{package_name::PackageName, pin};

use crate::{
    command::{Command, read_document},
    file::Paths,
    plan::{Plan, Project},
    report::{Format, IntoReport, Report},
};

/// Lists the pinned versions of the config.
#[derive(Debug, Clone)]
pub struct Pins {
    /// The config file to read
    pub config: PathBuf,
    /// How the pins are printed: `text`, or `json` for one object per line
    pub format: Format,
}

impl Command for Pins {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                  pure:   the flags
            .read() //                                       effect: sofi.toml
            .try_map(read_document) //                       pure:   the validated document
            .map(pin_listing) //                             pure:   the pins in name order
            .report() //                                     pure:   PinListing -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

fn pin_listing(
    (_, _, doc, lock, _): (
        Pins,
        String,
        crate::config::ConfigDocument,
        Option<crate::command::Lockfile>,
        crate::registries::Registries,
    ),
) -> PinListing {
    PinListing(lock.map(|l| l.pins).unwrap_or_else(|| doc.pins()))
}

impl Paths for Pins {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

/// The pins of a config, in the order of their names.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct PinListing(pin::Pins);

/// A line per pin; nothing is written.
impl IntoReport for PinListing {
    fn report(self, format: Format) -> Report {
        let line = |(name, pin): (&PackageName, &pin::Pin)| match format {
            Format::Text => format!("{name} {}", pin.version),
            Format::Json => serde_json::json!({
                "kind": "pin",
                "name": name.as_str(),
                "version": pin.version,
            })
            .to_string(),
        };
        Report { lines: self.0.iter().map(line).collect(), ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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

    #[test]
    fn cargo_toml_without_inline_pins_reads_pins_from_sofi_lock() -> TestResult {
        let cargo =
            "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\nlit = \"^3\"\n";
        let lock = "[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let answers = Responses {
            read: [
                (PathBuf::from("sofi.toml"), Ok(File::Missing { path: "sofi.toml".into() })),
                (
                    PathBuf::from("Cargo.toml"),
                    Ok(File::Found {
                        path: "Cargo.toml".into(),
                        bytes: cargo.as_bytes().to_vec(),
                        mode: None,
                    }),
                ),
                (
                    PathBuf::from("sofi.lock"),
                    Ok(File::Found {
                        path: "sofi.lock".into(),
                        bytes: lock.as_bytes().to_vec(),
                        mode: None,
                    }),
                ),
            ]
            .into(),
            ..Responses::default()
        };
        let report =
            round_report(run(pins(Format::Text), &answers, Verbosity::Normal)).ok_or("not done")?;
        assert_eq!(report.lines, ["lit 3.0.0"]);
        Ok(())
    }
}
