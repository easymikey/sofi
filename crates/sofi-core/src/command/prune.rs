//! `sofi prune`: the pins no entry of `[dependencies]` needs any more, out of
//! `[pins]`.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, add},
    config::{Config, SofiTomlMut},
    error,
    file::{self, Paths},
    package_name::PackageName,
    pin::{Pin, Pins},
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
            .try_map(Prune::parsed) //       pure:   text -> Config and its document
            .resolve() //                    effect: packuments of every entry
            .try_map(Trimmed::of) //         pure:   the search -> the pins it still needs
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

/// Why the config is left as it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The search still picked every pin.
    #[error("every pin of {} is needed by an entry", path.display())]
    #[diagnostic(help("run sofi remove <name> to drop an entry and its pins"))]
    NothingUnneeded {
        /// The config file.
        path: PathBuf,
    },
}

impl Prune {
    /// The config file read: its entries and the document to write back.
    fn parsed(read: Read<Self>) -> Result<(Config, (SofiTomlMut, PathBuf)), error::Error> {
        let (Self { config: asked, .. }, files, registries) = read.into_registered();
        let missing = || file::Error::Missing { path: asked };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(add::whole_file)?;
        let config = Config::read(&path, &text, registries)
            .map_err(|problems| error::Error::Config { problems })?;
        Ok((config, (doc, path)))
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
    fn of(resolved: Resolved<(Config, (SofiTomlMut, PathBuf))>) -> Result<Self, Error> {
        let ((_, (doc, path)), resolution) = resolved.into_parts();
        let found = Pins::from(&resolution);
        let (kept, dropped): (Vec<_>, Vec<_>) =
            doc.pins().into_iter().partition(|(name, _)| found.get(name).is_some());
        let text = doc.with_pins(&kept.into_iter().collect()).text();
        let trimmed = Self { path: path.clone(), text, dropped: dropped.into_iter().collect() };
        (!trimmed.dropped.is_empty()).then_some(trimmed).ok_or(Error::NothingUnneeded { path })
    }
}

/// A dropped pin as `--format json` prints it.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename = "pruned")]
struct Line<'a> {
    name: &'a str,
    version: &'a Version,
}

/// A dropped pin as a line of `format`.
fn line(format: Format, (name, Pin { version, .. }): (&PackageName, &Pin)) -> String {
    match format {
        Format::Text => format!("- {name} {version}"),
        // A line of strings always serializes.
        Format::Json => {
            serde_json::to_string(&Line { name: name.as_str(), version }).into_iter().collect()
        }
    }
}

impl IntoReport for Trimmed {
    fn report(self, format: Format) -> Report {
        Report {
            files: BTreeMap::from([(self.path, (self.text.into_bytes(), None))]),
            lines: self.dropped.iter().map(|pin| line(format, pin)).collect(),
            ..Report::default()
        }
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
        registry_url::RegistryUrl,
        secret::Text,
    };
    use rstest::rstest;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
icons = { version = \"2.0.0\", integrity = \"sha512-aQ==\" }
kit = { version = \"1.0.0\", integrity = \"sha512-aw==\" }
";
    const KIT: &str = r#"{"versions":{"1.0.0":{"dist":{"tarball":"https://r/kit.tgz","integrity":"sha512-aw=="}}}}"#;

    fn prune(format: Format, dry_run: bool) -> Prune {
        Prune { config: "sofi.toml".into(), format, dry_run }
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc` and what the registry says of `kit`.
    fn responses(config: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let found =
            File::Found { path: "sofi.toml".into(), bytes: config.as_bytes().to_vec(), mode: None };
        let registry = Registry { url: RegistryUrl::npmjs(), token: None };
        let key = ("kit".parse::<PackageName>()?, registry);
        Ok(Responses {
            read: [("sofi.toml".into(), Ok(found))].into_iter().collect(),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [(key, Ok(KIT.to_owned()))].into_iter().collect(),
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
    fn pins_that_are_all_needed_are_refused_with_the_way_to_free_one() -> Fallible {
        let needed =
            CONFIG.replace("icons = { version = \"2.0.0\", integrity = \"sha512-aQ==\" }\n", "");
        let round = run(prune(Format::Text, false), &responses(&needed)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot prune the pins", "every pin of sofi.toml is needed by an entry"]
        );
        let none = Error::NothingUnneeded { path: "sofi.toml".into() };
        let help = miette::Diagnostic::help(&none).map(|help| help.to_string());
        assert_eq!(help, Some("run sofi remove <name> to drop an entry and its pins".to_owned()));
        Ok(())
    }
}
