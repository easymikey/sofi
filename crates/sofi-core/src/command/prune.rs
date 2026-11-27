//! `sofi prune`: the pins no entry of `[dependencies]` needs any more, out of
//! `[pins]`.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, Libraries, Sought, add},
    config::{Config, SofiTomlMut},
    error,
    file::{self, Paths},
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
            .ready(self) //                  pure:   the flags
            .read() //                       effect: sofi.toml
            .try_map(Prune::parsed) //       pure:   text -> Config, its path libraries and its document
            .read() //                       effect: the package.json of every path library
            .try_map(Sought::rooted) //      pure:   every requirement the search starts from
            .resolve() //                    effect: packuments of every entry and library
            .map(Trimmed::of) //             pure:   the search -> the pins it still needs
            .report() //                     pure:   Trimmed -> Report
    }

    fn format(&self) -> Format {
        self.format
    }

    fn write(&self) -> Write {
        Write::from(self.dry_run)
    }
}

impl Paths for Prune {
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

impl Prune {
    /// The config file read: its entries and the document to write back.
    fn parsed(read: Read<Self>) -> Result<Sought<(SofiTomlMut, PathBuf)>, error::Error> {
        let (Self { config: asked, .. }, files, registries) = read.into_registered();
        let missing = || file::Error::Missing { path: asked };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(add::whole_file)?;
        let config = Config::read(&path, &text, registries)
            .map_err(|problems| error::Error::Config { problems })?;
        Ok(Sought::new(config, Libraries::of(&doc)?, (doc, path)))
    }
}

/// The config text without the pins the search did not pick, and those it dropped.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Trimmed {
    path: PathBuf,
    text: String,
    dropped: Pins,
}

impl Trimmed {
    /// A pin stays as it is written when the search still picked its
    /// package, and goes when it did not; nothing is added or moved.
    fn of(resolved: Resolved<Sought<(SofiTomlMut, PathBuf)>>) -> Self {
        let (Sought { carried: (doc, path), .. }, resolution) = resolved.into_parts();
        let found = Pins::from(&resolution);
        let (kept, dropped): (Vec<_>, Vec<_>) =
            doc.pins().into_iter().partition(|(name, _)| found.get(name).is_some());
        let text = doc.with_pins(&kept.into_iter().collect()).text();
        Self { path, text, dropped: dropped.into_iter().collect() }
    }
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

impl IntoReport for Trimmed {
    fn report(self, format: Format) -> Report {
        let dropped: Vec<String> =
            self.dropped.iter().map(|pin| pruned_line(format, pin)).collect();
        let files = BTreeMap::from([(self.path, (self.text.into_bytes(), None))])
            .into_iter()
            .filter(|_| !dropped.is_empty())
            .collect();
        let told = Some(dropped).filter(|dropped| !dropped.is_empty());
        let nothing = || match format {
            Format::Text => "nothing to prune".to_owned(),
            Format::Json => Line::NothingToPrune.json(),
        };
        let lines = told.unwrap_or_else(|| vec![nothing()]);
        Report { files, lines, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{reported, requested, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Responses},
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
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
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

    fn shown(report: &Report) -> String {
        let files = report
            .files
            .iter()
            .map(|(p, (b, m))| format!("{p:?} {m:?}\n{}", from_utf8(b).unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n---\n{files}\n---\n{:?}", report.lines.join("\n"), report.status)
    }

    fn report(command: Prune, config: &str) -> Result<Report, Box<dyn core::error::Error>> {
        let round = run(command, &responses(config)?, Verbosity::Normal);
        Ok(reported(round).ok_or("not done")?)
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(prune(Format::Text, false), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 0)));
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

        insta::assert_snapshot!(name, shown(&report));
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
    fn pins_that_are_all_needed_are_told_and_nothing_is_written(
        #[case] format: Format,
        #[case] dry_run: bool,
        #[case] line: &str,
    ) -> Fallible {
        let needed =
            CONFIG.replace("icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n", "");

        let report = report(prune(format, dry_run), &needed)?;

        assert_eq!(report.lines, [line]);
        assert!(report.files.is_empty());
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }
}
