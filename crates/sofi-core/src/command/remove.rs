//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use std::path::{Path, PathBuf};

use crate::{
    command::{Command, PathLibraries, ProjectRoots, add, prune::pruned_line},
    config::{Config, ConfigDocument, Problem, Section},
    error, file,
    package_name::PackageName,
    pin::Pins,
    plan::{Plan, Project, answer::Read, stage},
    range::Version,
    report::{Format, Report},
};

/// Deletes a `[dependencies]` entry and the pins its tree no longer needs.
#[derive(Debug, Clone, clap::Args)]
pub struct Remove {
    /// The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`
    pub name: String,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the results are printed: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Remove {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let format = self.format;
        project
            .ready(self) //                                      pure:   the flags
            .read() //                                           effect: sofi.toml
            .try_map(Removal::of) //                             pure:   text -> Removal, with the config left
            .and_then(move |(removal, roots), plan| removal.read_remaining(roots, plan, format))
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why the entry cannot be removed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file has entries, and not this one.
    #[error("{name} is not in {} of {}", Section::Dependencies.in_file(path), path.display())]
    #[diagnostic(help("the entries are {}", .entry_names.join(", ")))]
    NotAnEntry {
        /// The name asked for.
        name: String,
        /// The config file.
        path: PathBuf,
        /// The entries there are.
        entry_names: Vec<String>,
    },
    /// The config file has no entry at all.
    #[error("{name} is not in {} of {}", Section::Dependencies.in_file(path), path.display())]
    #[diagnostic(help("run sofi add <package> to add a library"))]
    NoEntries {
        /// The name asked for.
        name: String,
        /// The config file.
        path: PathBuf,
    },
}

fn require_entry(name: &str, path: &Path, entry_names: Vec<String>) -> Result<(), Error> {
    match (entry_names.is_empty(), entry_names.iter().any(|entry| entry == name)) {
        (_, true) => Ok(()),
        (true, false) => Err(Error::NoEntries { name: name.into(), path: path.into() }),
        (false, false) => {
            Err(Error::NotAnEntry { name: name.into(), path: path.into(), entry_names })
        }
    }
}

/// The config without the entry, its pins as they were.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Removal {
    path: PathBuf,
    doc: ConfigDocument,
    stored_pins: Pins,
    /// The output file of the removed entry.
    output: Option<String>,
    /// What is wrong with the entries that are left: the pins stay.
    config_problems: Vec<Problem>,
}

impl Removal {
    /// The file read: the entry must be in it. The entries that are left are
    /// the search's; none when `config_problems` is not empty.
    fn of(read: Read<Remove>) -> Result<(Self, ProjectRoots<(), PathLibraries>), error::Error> {
        let (Remove { config: asked, name, .. }, config_file, _, registries) =
            read.into_config_parts();
        let (path, text) = config_file.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let doc = ConfigDocument::parse(&path, &text).map_err(add::config_file_error)?;
        require_entry(&name, &path, doc.names())?;
        let output = doc.output_of(&name);
        let stored_pins = doc.pins();
        let doc = doc.without_dependency(&name).map_err(add::config_file_error)?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let remaining_config = Config::read(&path, &doc.text(), registries.clone());
        let (config, libraries, config_problems) = match remaining_config {
            Ok(rest) => (rest, PathLibraries::from_config(&doc)?, Vec::new()),
            Err(problems) => (Config::empty(dir, registries), PathLibraries::default(), problems),
        };
        Ok((
            Self { path, doc, stored_pins, output, config_problems },
            ProjectRoots::new(config, libraries, ()),
        ))
    }

    fn read_remaining(
        self,
        roots: ProjectRoots<(), PathLibraries>,
        plan: Plan<'_, (), stage::Loaded>,
        format: Format,
    ) -> Plan<'_, Report> {
        plan.map(|()| roots)
            .read()
            .try_map(ProjectRoots::with_library_requirements)
            .attempt()
            .and_then(move |roots, plan| finish(self, roots, plan, format))
    }

    /// The config edit and report lines after resolving the remaining dependencies.
    fn report(self, resolved_pins: Result<Pins, PruneWarning>, format: Format) -> Report {
        let Self { path, doc, stored_pins, output, config_problems } = self;
        let entry_warnings =
            config_problems.into_iter().map(PruneWarning::Entry).collect::<Vec<_>>();
        let pruned = resolved_pins.and_then(|found| prune_unused_pins(&stored_pins, found, format));
        let (doc, lines, warnings) = match (entry_warnings.is_empty(), pruned) {
            (true, Ok((retained, lines))) => (doc.with_pins(&retained), lines, Vec::new()),
            (true, Err(warning)) => (doc, Vec::new(), vec![warning]),
            (false, _) => (doc, Vec::new(), entry_warnings),
        };
        let warnings = warnings.iter().flat_map(|warning| warning.lines(format)).collect();
        let (stdout, stderr) = match format {
            Format::Text => (warnings, Vec::new()),
            Format::Json => (Vec::new(), warnings),
        };
        let unused = output.as_deref().and_then(|file| UnusedOutput { path: file }.line(format));
        Report {
            lines: lines.into_iter().chain(stdout).chain(unused).collect(),
            stderr,
            ..Report::config_edit(path, doc.text())
        }
    }
}

fn finish(
    removal: Removal,
    roots: Result<ProjectRoots<()>, error::Error>,
    plan: Plan<'_, (), stage::Loaded>,
    format: Format,
) -> Plan<'_, Report> {
    match roots {
        Ok(roots) => plan
            .map(|()| roots)
            .try_resolve()
            .map(|search| {
                search
                    .map(|resolved| Pins::from(&resolved.into_parts().1))
                    .map_err(|(_, error)| PruneWarning::Cause(error.to_string()))
            })
            .map(|pins| removal.report(pins, format))
            .report(),
        Err(error) => plan
            .map(|()| removal.report(Err(PruneWarning::from_read_error(&error)), format))
            .report(),
    }
}

fn prune_unused_pins(
    stored: &Pins,
    resolved: Pins,
    format: Format,
) -> Result<(Pins, Vec<String>), PruneWarning> {
    let retained = resolved
        .into_iter()
        .map(|(name, pin)| match stored.get(&name) {
            Some(kept) if kept.version == pin.version => Ok((name, kept.clone())),
            _ => Err(PruneWarning::UnpinnedVersion(name, pin.version)),
        })
        .collect::<Result<Pins, _>>()?;
    let lines = stored
        .iter()
        .filter(|(name, _)| retained.get(*name).is_none())
        .map(|pin| pruned_line(format, pin))
        .collect();
    Ok((retained, lines))
}

/// Why the pins stay as they were: a warning, as the run did not fail.
#[derive(Debug)]
enum PruneWarning {
    /// A remaining library could not be read or its dependencies resolved.
    Cause(String),
    /// The remaining tree needs a release that is absent from the stored pins.
    UnpinnedVersion(PackageName, Version),
    /// An entry of the config file is broken; `sofi update` fails on it too.
    Entry(Problem),
}

impl PruneWarning {
    fn from_read_error(error: &error::Error) -> Self {
        use core::error::Error as _;
        Self::Cause(error.source().map(ToString::to_string).unwrap_or_else(|| error.to_string()))
    }

    fn lines(&self, format: Format) -> Vec<String> {
        let message = "cannot prune the pins";
        let (cause, help) = match self {
            Self::Cause(cause) => (cause.clone(), "run sofi update"),
            Self::UnpinnedVersion(name, version) => (
                format!("the remaining dependencies need {name}@{version}, which is not pinned"),
                "run sofi update",
            ),
            Self::Entry(problem) => (problem.to_string(), "fix the entry, then run sofi update"),
        };
        match format {
            Format::Text => vec![format!("warning: {message}: {cause}"), format!("help: {help}")],
            Format::Json => vec![
                serde_json::json!({
                    "kind": "warning",
                    "message": message,
                    "severity": "warning",
                    "causes": [cause],
                    "labels": [],
                    "related": [],
                    "help": help,
                })
                .to_string(),
            ],
        }
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename = "unused_output")]
struct UnusedOutput<'a> {
    path: &'a str,
}

impl UnusedOutput<'_> {
    fn line(&self, format: Format) -> Option<String> {
        let Self { path } = self;
        match format {
            Format::Text => Some(format!("{path} is no longer generated; delete it if unused")),
            Format::Json => serde_json::to_string(self).ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::{
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Requests, Responses},
        file::File,
        registry_url::RegistryUrl,
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
lit = { version = \"^3\", output = \"lit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const BROKEN: &str = "[dependencies]
kit = { path = \"p\", version = \"^1\", output = \"kit.rs\" }
lit = { version = \"^3\", output = \"lit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const LIBRARY: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
ui = { path = \"ui\", output = \"ui.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const UI: &str = r#"{"dependencies":{"lit":"^3"}}"#;
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const LIT_2: &str = r#"{"versions":{"2.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    fn remove(name: &str) -> Remove {
        Remove { name: name.to_owned(), config: "sofi.toml".into(), format: Format::Text }
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc`, a library folder `ui` that asks for `lit` and, when given, what
    /// the registry says of `lit`.
    fn responses(
        config: &str,
        lit: Option<&str>,
    ) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let name = "lit".parse::<PackageName>()?;
        let packument =
            lit.map(|text| ((name, registry), Ok(text.to_owned()))).into_iter().collect();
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

    fn removal_report(command: Remove, responses: &Responses) -> Option<Report> {
        round_report(run(command, responses, Verbosity::Normal))
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(remove("kit"), &Responses::default(), Verbosity::Verbose);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                3
            ))
        );
    }

    #[rstest]
    #[case::the_pins_only_the_removed_entry_needed_go(
        "kit",
        CONFIG,
        Some(LIT),
        "the_pins_only_the_removed_entry_needed_go"
    )]
    #[case::a_search_that_fails_still_removes_the_entry(
        "kit",
        CONFIG,
        Some(LIT_2),
        "a_search_that_fails_still_removes_the_entry"
    )]
    #[case::another_broken_entry_stays_and_so_do_the_pins(
        "lit",
        BROKEN,
        None,
        "another_broken_entry_stays_and_so_do_the_pins"
    )]
    fn a_removed_entry_leaves_the_file_as_written(
        #[case] entry: &str,
        #[case] config: &str,
        #[case] lit: Option<&str>,
        #[case] name: &str,
    ) -> Fallible {
        let report = removal_report(remove(entry), &responses(config, lit)?).ok_or("not done")?;

        insta::assert_snapshot!(name, report_snapshot(&report));
        Ok(())
    }

    #[test]
    fn a_pin_only_a_path_library_needs_stays() -> Fallible {
        let report =
            removal_report(remove("kit"), &responses(LIBRARY, Some(LIT))?).ok_or("not done")?;

        assert_eq!(
            report.lines,
            ["- kit 1.0.0", "kit.rs is no longer generated; delete it if unused"]
        );
        Ok(())
    }

    #[rstest]
    #[case::hand_edited_range(CONFIG.replace("^3", "^2"), LIT_2)]
    #[case::missing_pin(CONFIG.replace("lit = { version = \"3.0.0\"", "old = { version = \"3.0.0\""), LIT)]
    fn removing_keeps_all_pins_and_warns_when_the_remaining_pins_cannot_satisfy_the_tree(
        #[case] config: String,
        #[case] registry: &str,
    ) -> Fallible {
        let command = Remove { format: Format::Json, ..remove("kit") };
        let report =
            removal_report(command, &responses(&config, Some(registry))?).ok_or("not done")?;

        let written =
            report.effects.written_bytes(Path::new("sofi.toml")).ok_or("no config edit")?;
        let expected = config.replace("kit = { version = \"^1\", output = \"kit.rs\" }\n", "");
        assert_eq!(from_utf8(written)?, expected);
        assert_eq!(report.lines, [r#"{"kind":"unused_output","path":"kit.rs"}"#]);
        let warning: serde_json::Value = serde_json::from_str(&report.stderr.join("\n"))?;
        assert_eq!(warning["kind"], "warning");
        assert_eq!(warning["help"], "run sofi update");
        Ok(())
    }

    #[rstest]
    #[case::an_entry_that_is_not_there_names_those_that_are(
        "nope",
        CONFIG,
        &["cannot remove the library", "nope is not in [dependencies] of sofi.toml"],
        (
            Error::NotAnEntry {
            name: "nope".to_owned(),
            path: "sofi.toml".into(),
            entry_names: vec!["kit".to_owned(), "lit".to_owned()],
            },
            "the entries are kit, lit"
        )
    )]
    #[case::a_config_without_entries_says_to_add_one(
        "kit",
        "",
        &["cannot remove the library", "kit is not in [dependencies] of sofi.toml"],
        (Error::NoEntries { name: "kit".to_owned(), path: "sofi.toml".into() }, "run sofi add <package> to add a library")
    )]
    fn a_missing_entry_fails_with_the_way_out(
        #[case] entry: &str,
        #[case] config: &str,
        #[case] chain: &[&str],
        #[case] cause: (Error, &str),
    ) -> Fallible {
        let round = run(remove(entry), &responses(config, None)?, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let links = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(links.map(ToString::to_string).collect::<Vec<_>>(), chain);
        let (cause, expected) = cause;
        let shown = miette::Diagnostic::help(&cause).map(|text| text.to_string());
        assert_eq!(shown, Some(expected.to_owned()));
        Ok(())
    }
}
