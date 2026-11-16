//! `sofi pins`: the versions `[pins]` holds, read from the config alone.

use alloc::collections::BTreeMap;
use std::path::PathBuf;

use crate::{
    command::{Command, add},
    config::ConfigDoc,
    error,
    file::{self, Paths},
    package::{PackageName, Version},
    plan::{Plan, Project, answer::Read},
    report::{Format, IntoReport, Report},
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
            .ready(self) //            pure:   the flags
            .read() //                 effect: sofi.toml
            .try_map(Pinned::of) //    pure:   text -> Pinned
            .report() //               pure:   Pinned -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl Paths for Pins {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }
}

/// The pins of a config, in the order of their names.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Pinned {
    pins: BTreeMap<PackageName, Version>,
}

impl Pinned {
    /// The config file read: its pins, and nothing else of it.
    fn of(read: Read<Pins>) -> Result<Self, error::Error> {
        let (Pins { config, .. }, files) = read.into_parts();
        let missing = || file::Error::Missing { path: config };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = ConfigDoc::parse(&path, &text).map_err(add::whole_file)?;
        let pins = doc.pins().into_iter().map(|(name, pin)| (name, pin.version)).collect();
        Ok(Self { pins })
    }
}

/// A line per pin; nothing is written.
impl IntoReport for Pinned {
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
        Report { lines: self.pins.into_iter().map(line).collect(), ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::Verdict;
    use crate::{
        app::{failed, reported, requested, run},
        event::Verbosity,
        exchange::{Request, Responses},
        file::File,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
lit = { version = \"3.0.0\", integrity = \"sha512-l\" }
kit = { version = \"1.0.0\", integrity = \"sha512-k\" }
";

    fn pins(format: Format) -> Pins {
        Pins { config: "sofi.toml".into(), format }
    }

    fn responses(file: File) -> Responses {
        Responses {
            read: [("sofi.toml".into(), Ok(file))].into_iter().collect(),
            ..Responses::default()
        }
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
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 1)));
    }

    #[test]
    fn a_pin_is_a_line_by_name_in_either_format_and_nothing_is_written() -> Fallible {
        let text = reported(run(pins(Format::Text), &found(CONFIG), Verbosity::Normal));
        let json = reported(run(pins(Format::Json), &found(CONFIG), Verbosity::Normal));
        let (text, json) = (text.ok_or("not done")?, json.ok_or("not done")?);

        assert_eq!(text.lines, ["kit 1.0.0", "lit 3.0.0"]);
        assert_eq!(
            json.lines,
            [
                r#"{"kind":"pin","name":"kit","version":"1.0.0"}"#,
                r#"{"kind":"pin","name":"lit","version":"3.0.0"}"#,
            ]
        );
        assert!(text.files.is_empty() && json.files.is_empty());
        assert_eq!(text.verdict, Verdict::Clean);
        Ok(())
    }

    #[test]
    fn a_config_without_pins_lists_nothing() -> Fallible {
        let report =
            reported(run(pins(Format::Text), &found("[dependencies]\n"), Verbosity::Normal));
        assert_eq!(report.ok_or("not done")?.lines, [""; 0]);
        Ok(())
    }

    #[test]
    fn a_config_that_is_not_there_fails() -> Fallible {
        let missing = responses(File::Missing { path: "sofi.toml".into() });
        let error = failed(run(pins(Format::Text), &missing, Verbosity::Normal));
        let error = error.ok_or("did not fail")?;
        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot use the files of the project", "sofi.toml does not exist"]
        );
        Ok(())
    }

    #[test]
    fn the_format_of_the_command_is_the_flag() {
        assert_eq!(Command::format(&pins(Format::Json)), Format::Json);
    }
}
