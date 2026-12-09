//! `sofi prune`: the pins no entry of `[dependencies]` needs any more, out of
//! `[pins]`.

use std::path::PathBuf;

use crate::{
    command::{Command, PathLibraries, ProjectRoots, add},
    config::{Config, ConfigDocument},
    error, file,
    package_name::PackageName,
    pin::{Pin, PinDiff, Pins},
    plan::{
        Plan, Project,
        answer::{Read, Resolved},
    },
    range::Version,
    report::{Format, IntoReport, Report, Write},
};

/// Drops the pins no entry needs any more.
#[derive(Debug, Clone, clap::Args)]
pub struct Prune {
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the dropped pins are printed: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
    /// Say what would be written and write nothing
    #[arg(long)]
    pub dry_run: bool,
}

impl Command for Prune {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                      pure:   the flags
            .read() //                                           effect: sofi.toml
            .try_map(Prune::project_roots) //                    pure:   text -> Config, its path libraries and its document
            .read() //                                           effect: the package.json of every path library
            .try_map(ProjectRoots::with_library_requirements) // pure:   every requirement the search starts from
            .resolve() //                                        effect: packuments of every entry and library
            .map(prune_pins) //                                  pure:   the search -> the pins it still needs
            .report() //                                         pure:   PruneResult -> Report
    }

    fn format(&self) -> Format {
        self.format
    }

    fn write(&self) -> Write {
        Write::from(self.dry_run)
    }
}

impl Prune {
    /// The config file read: its entries and the document to write back.
    fn project_roots(
        read: Read<Self>,
    ) -> Result<ProjectRoots<(ConfigDocument, PathBuf), PathLibraries>, error::Error> {
        let (Self { config: asked, .. }, config_file, _, registries) = read.into_config_parts();
        let (path, text) = config_file.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let doc = ConfigDocument::parse(&path, &text).map_err(add::config_file_error)?;
        let config = Config::read(&path, &text, registries)
            .map_err(|problems| error::Error::Config { problems })?;
        Ok(ProjectRoots::new(config, PathLibraries::from_config(&doc)?, (doc, path)))
    }
}

/// The config text without the pins the search did not pick, and those it dropped.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
enum PruneResult {
    Unchanged,
    Pruned { path: PathBuf, text: String, dropped: Pins },
}

/// Keep each pin as written when the search still picked its package.
fn prune_pins(resolved: Resolved<ProjectRoots<(ConfigDocument, PathBuf)>>) -> PruneResult {
    let (ProjectRoots { command_data: (doc, path), .. }, resolution) = resolved.into_parts();
    let resolved_pins = Pins::from(&resolution);
    let (retained_pins, dropped): (Vec<_>, Vec<_>) =
        doc.pins().into_iter().partition(|(name, _)| resolved_pins.get(name).is_some());
    if dropped.is_empty() {
        return PruneResult::Unchanged;
    }
    let text = doc.with_pins(&retained_pins.into_iter().collect()).text();
    PruneResult::Pruned { path, text, dropped: dropped.into_iter().collect() }
}

/// A result line of `--format json`.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Line<'a> {
    /// A new pin.
    Added { name: &'a str, version: &'a Version },
    /// A pin at a different version.
    Updated { name: &'a str, from: &'a Version, to: &'a Version },
    /// A pin with changed integrity.
    Repacked { name: &'a str, version: &'a Version },
    /// A pin dropped.
    Pruned { name: &'a str, version: &'a Version },
    /// Every pin is needed.
    NothingToPrune,
}

impl Line<'_> {
    /// Serializes a line whose fields are all strings.
    fn json(self) -> String {
        serde_json::to_string(&self).into_iter().collect()
    }
}

/// Renders a pin change as a JSON record.
pub(super) fn pin_change_json(change: &PinDiff) -> String {
    let line = match change {
        PinDiff::Added(name, pin) => Line::Added { name: name.as_str(), version: &pin.version },
        PinDiff::Removed(name, pin) => Line::Pruned { name: name.as_str(), version: &pin.version },
        PinDiff::Updated { name, from, to } => {
            Line::Updated { name: name.as_str(), from: &from.version, to: &to.version }
        }
        PinDiff::Repacked { name, to, .. } => {
            Line::Repacked { name: name.as_str(), version: &to.version }
        }
    };
    line.json()
}

/// Renders the same dropped pin result for `prune` and `remove`.
pub(super) fn pruned_line(format: Format, (name, pin): (&PackageName, &Pin)) -> String {
    match format {
        Format::Text => format!("- {name} {}", pin.version),
        Format::Json => Line::Pruned { name: name.as_str(), version: &pin.version }.json(),
    }
}

impl IntoReport for PruneResult {
    fn report(self, format: Format) -> Report {
        match self {
            Self::Unchanged => Report {
                lines: vec![match format {
                    Format::Text => "nothing to prune".to_owned(),
                    Format::Json => Line::NothingToPrune.json(),
                }],
                ..Report::default()
            },
            Self::Pruned { path, text, dropped } => Report {
                lines: dropped.iter().map(|pin| pruned_line(format, pin)).collect(),
                ..Report::config_edit(path, text)
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{pending_requests, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Requests, Responses},
        file::File,
        registry_url::RegistryUrl,
        report::ExitStatus,
        secret::Text,
    };
    use rstest::rstest;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const LIBRARY: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
ui = { path = \"ui\", output = \"ui.rs\" }

[pins]
icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const KIT: &str = r#"{"versions":{"1.0.0":{"dist":{"tarball":"https://r/kit.tgz","integrity":"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const UI: &str = r#"{"dependencies":{"lit":"^3"}}"#;

    fn prune(format: Format, dry_run: bool) -> Prune {
        Prune { config: "sofi.toml".into(), format, dry_run }
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc`, a library folder `ui` that asks for `lit`, and what the registry says of `kit` and `lit`.
    fn responses(config: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let key = |name: &str| name.parse::<PackageName>().map(|name| (name, registry.clone()));
        let packument = [("kit", KIT), ("lit", LIT)]
            .into_iter()
            .map(|(name, text)| Ok((key(name)?, Ok(text.to_owned()))))
            .collect::<Result<_, crate::range::ParseError>>()?;
        Ok(Responses {
            read: sofi_toml_only([found("sofi.toml", config), found("ui/package.json", UI)]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument,
            ..Responses::default()
        })
    }

    use core::str::from_utf8;

    fn report_snapshot(report: &Report) -> String {
        use crate::report::FileOp;
        let files = report
            .effects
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

    fn report(command: Prune, config: &str) -> Result<Report, Box<dyn core::error::Error>> {
        let round = run(command, &responses(config)?, Verbosity::Normal);
        Ok(round_report(round).ok_or("not done")?)
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(prune(Format::Text, false), &Responses::default(), Verbosity::Normal);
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
    #[case::a_pin_the_search_did_not_pick_goes(
        Format::Text,
        false,
        "a_pin_the_search_did_not_pick_goes"
    )]
    #[case::json_is_an_object_per_dropped_pin(
        Format::Json,
        false,
        "json_is_an_object_per_dropped_pin"
    )]
    #[case::a_dry_run_says_what_would_be_written(
        Format::Text,
        true,
        "a_dry_run_says_what_would_be_written"
    )]
    fn pruning_reports_the_dropped_pins(
        #[case] format: Format,
        #[case] dry_run: bool,
        #[case] name: &str,
    ) -> Fallible {
        let report = report(prune(format, dry_run), CONFIG)?;

        insta::assert_snapshot!(name, report_snapshot(&report));
        Ok(())
    }

    #[test]
    fn a_pin_only_a_path_library_needs_stays() -> Fallible {
        let report = report(prune(Format::Text, false), LIBRARY)?;

        assert_eq!(report.lines, ["- icons 2.0.0"]);
        Ok(())
    }

    #[rstest]
    #[case::text(Format::Text, false, "nothing to prune")]
    #[case::json(Format::Json, false, r#"{"kind":"nothing_to_prune"}"#)]
    #[case::dry_run(Format::Text, true, "nothing to prune")]
    fn pruning_reports_when_every_pin_is_needed_without_writing(
        #[case] format: Format,
        #[case] dry_run: bool,
        #[case] line: &str,
    ) -> Fallible {
        let needed =
            CONFIG.replace("icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n", "");

        let report = report(prune(format, dry_run), &needed)?;

        assert_eq!(report.lines, [line]);
        assert!(report.effects.is_empty());
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }
}
