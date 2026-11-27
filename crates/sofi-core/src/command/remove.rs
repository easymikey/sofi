//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, Libraries, Sought, add, prune::pruned_line},
    config::{Config, Problem, Section, SofiTomlMut},
    error,
    file::{self, Paths},
    package_name::PackageName,
    pin::{Pin, Pins},
    plan::{
        Plan, Project, Unsearched,
        answer::{Read, Resolved},
    },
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
            .ready(self) //                                           pure:   the flags
            .read() //                                                effect: sofi.toml
            .try_map(Removal::of) //                                  pure:   text -> Removal, with the config left
            .read() //                                                effect: the package.json of every path library left
            .try_map(Sought::rooted) //                               pure:   every requirement the search starts from
            .try_resolve() //                                         effect: packuments of the entries left; a failure of the search is kept
            .map(move |search| pruned(search, format))
            .report() //                                              pure:   the report as it is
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
    #[diagnostic(help("the entries are {}", .known.join(", ")))]
    NotAnEntry {
        /// The name asked for.
        name: String,
        /// The config file.
        path: PathBuf,
        /// The entries there are.
        known: Vec<String>,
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

impl Paths for Remove {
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

/// The config without the entry, its pins as they were.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Removal {
    path: PathBuf,
    doc: SofiTomlMut,
    stored: Pins,
    /// The output file of the removed entry.
    output: Option<String>,
    /// What is wrong with the entries that are left: the pins stay.
    unread: Vec<Problem>,
}

impl Removal {
    /// The file read: the entry must be in it. The entries that are left are
    /// the search's; none when `unread` is not empty.
    fn of(read: Read<Remove>) -> Result<Sought<Self>, error::Error> {
        let (Remove { config: asked, name, .. }, files, registries) = read.into_registered();
        let missing = || file::Error::Missing { path: asked };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(add::whole_file)?;
        let known = doc.names();
        let absent = match (known.contains(&name), known.as_slice()) {
            (true, _) => None,
            (false, []) => Some(Error::NoEntries { name: name.clone(), path: path.clone() }),
            (false, _) => Some(Error::NotAnEntry { name: name.clone(), path: path.clone(), known }),
        };
        absent.map(|error| Err(error::Error::from(error))).unwrap_or(Ok(()))?;
        let output = doc.output_of(&name);
        let stored = doc.pins();
        let doc = doc.without_dependency(&name).map_err(add::whole_file)?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let (config, libraries, unread) = match Config::read(&path, &doc.text(), registries.clone())
        {
            Ok(rest) => (rest, Libraries::of(&doc)?, Vec::new()),
            Err(problems) => (Config::empty(dir, registries), Libraries::default(), problems),
        };
        Ok(Sought::new(config, libraries, Self { path, doc, stored, output, unread }))
    }

    /// The config to write when the search found `found`, or why the pins stay.
    fn pruned(self, found: Result<Pins, Unsearched>, format: Format) -> Report {
        let Self { path, doc, stored, output, unread } = self;
        let ((doc, lines), warnings) = match (unread.is_empty(), found) {
            (true, Ok(found)) => (dropped(doc, &stored, found, format), Vec::new()),
            (true, Err(error)) => ((doc, Vec::new()), vec![Unpruned::Search(error)]),
            (false, _) => ((doc, Vec::new()), unread.into_iter().map(Unpruned::Entry).collect()),
        };
        let warnings = warnings.iter().flat_map(|warning| warning.lines(format)).collect();
        let (stdout, stderr) = match format {
            Format::Text => (warnings, Vec::new()),
            Format::Json => (Vec::new(), warnings),
        };
        let unused = output.as_deref().and_then(|file| UnusedOutput { path: file }.line(format));
        Report {
            files: BTreeMap::from([(path, (doc.text().into_bytes(), None))]),
            lines: lines.into_iter().chain(stdout).chain(unused).collect(),
            stderr,
            ..Report::default()
        }
    }
}

/// `doc` with the pins `found`, each with its stored integrity when the
/// version is the same, and a line for each pin that is gone.
fn dropped(
    doc: SofiTomlMut,
    stored: &Pins,
    found: Pins,
    format: Format,
) -> (SofiTomlMut, Vec<String>) {
    let keep = |(name, pin): (PackageName, Pin)| {
        let was = stored.get(&name).filter(|was| was.version == pin.version);
        (name, was.cloned().unwrap_or(pin))
    };
    let pins: Pins = found.into_iter().map(keep).collect();
    let lines = stored
        .iter()
        .filter(|(name, _)| pins.get(*name).is_none())
        .map(|pin| pruned_line(format, pin))
        .collect();
    (doc.with_pins(&pins), lines)
}

/// Why the pins stay as they were: a warning, as the run did not fail.
#[derive(Debug)]
enum Unpruned {
    /// No version of a package fits, or a registry did not answer.
    Search(Unsearched),
    /// An entry of the config file is broken; `sofi update` fails on it too.
    Entry(Problem),
}

impl Unpruned {
    fn lines(&self, format: Format) -> Vec<String> {
        let message = "cannot prune the pins";
        let (cause, help) = match self {
            Self::Search(error) => (error.to_string(), "run sofi update"),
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

/// The pins the search no longer found are dropped; a search that
/// failed drops none.
fn pruned(
    search: Result<Resolved<Sought<Removal>>, (Sought<Removal>, Unsearched)>,
    format: Format,
) -> Report {
    match search {
        Ok(resolved) => {
            let (sought, resolution) = resolved.into_parts();
            sought.carried.pruned(Ok(Pins::from(&resolution)), format)
        }
        Err((sought, error)) => sought.carried.pruned(Err(error), format),
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::{
        cli::{failed, reported, requested, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Responses},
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
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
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

    fn shown(report: &Report) -> String {
        let files = report
            .files
            .iter()
            .map(|(p, (b, m))| format!("{p:?} {m:?}\n{}", from_utf8(b).unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n---\n{files}\n---\n{:?}", report.lines.join("\n"), report.status)
    }

    fn done(command: Remove, responses: &Responses) -> Option<Report> {
        reported(run(command, responses, Verbosity::Normal))
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(remove("kit"), &Responses::default(), Verbosity::Verbose);
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 1)));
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
        let report = done(remove(entry), &responses(config, lit)?).ok_or("not done")?;

        insta::assert_snapshot!(name, shown(&report));
        Ok(())
    }

    #[test]
    fn a_pin_only_a_path_library_needs_stays() -> Fallible {
        let report = done(remove("kit"), &responses(LIBRARY, Some(LIT))?).ok_or("not done")?;

        assert_eq!(
            report.lines,
            ["- kit 1.0.0", "kit.rs is no longer generated; delete it if unused"]
        );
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
            known: vec!["kit".to_owned(), "lit".to_owned()],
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

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let links = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(links.map(ToString::to_string).collect::<Vec<_>>(), chain);
        let (cause, expected) = cause;
        let shown = miette::Diagnostic::help(&cause).map(|text| text.to_string());
        assert_eq!(shown, Some(expected.to_owned()));
        Ok(())
    }
}
