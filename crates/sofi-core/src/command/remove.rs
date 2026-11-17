//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, add},
    config::{Config, Problem, SofiTomlMut},
    error,
    file::{self, Paths},
    npmrc::Registries,
    package::{PackageName, Pin, PinDiff, Pins},
    plan::{
        Plan, Project, Resolvable, Unsearched,
        answer::{Read, Resolved},
    },
    report::Report,
    resolve::{Preferences, Requirements},
};

/// Deletes a `[dependencies]` entry and the pins its tree no longer needs.
#[derive(Debug, Clone, clap::Args)]
pub struct Remove {
    /// The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`
    pub name: String,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
}

impl Command for Remove {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                           pure:   the flags
            .read() //                                                effect: sofi.toml
            .try_map(Removal::of) //                                  pure:   text -> Removal
            .try_resolve() //                                         effect: packuments of the entries left; a failure of the search is kept
            .map(pruned) //                                           pure:   the search, or its error -> Report
            .report() //                                              pure:   the report as it is
    }
}

/// Why the entry cannot be removed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file has entries, and not this one.
    #[error("{name} is not in [dependencies]")]
    #[diagnostic(help("the entries are {}", .known.join(", ")))]
    NotAnEntry {
        /// The name asked for.
        name: String,
        /// The entries there are.
        known: Vec<String>,
    },
    /// The config file has no entry at all.
    #[error("{name} is not in [dependencies]")]
    #[diagnostic(help("run sofi add <package> to add a library"))]
    NoEntries {
        /// The name asked for.
        name: String,
    },
}

impl Paths for Remove {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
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
    /// Said when the entry had an output file, which stays.
    note: Option<String>,
    /// The entries that are left, to search from; empty when `unread` is not.
    config: Config,
    /// What is wrong with the entries that are left: the pins stay.
    unread: Vec<Problem>,
}

impl Removal {
    /// The file read: the entry must be in it.
    fn of(read: Read<Remove>) -> Result<Self, error::Error> {
        let (Remove { config: asked, name }, files, registries) = read.into_registered();
        let missing = || file::Error::Missing { path: asked };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(add::whole_file)?;
        let known = doc.names();
        let absent = match (known.contains(&name), known.as_slice()) {
            (true, _) => None,
            (false, []) => Some(Error::NoEntries { name: name.clone() }),
            (false, _) => Some(Error::NotAnEntry { name: name.clone(), known }),
        };
        absent.map(|error| Err(error::Error::from(error))).unwrap_or(Ok(()))?;
        let note = doc
            .output_of(&name)
            .map(|output| format!("{output} is no longer generated; delete it if unused"));
        let stored = doc.pins();
        let doc = doc.without_dependency(&name).map_err(add::whole_file)?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let (config, unread) = Config::read(&path, &doc.text(), registries.clone())
            .map(|rest| (rest, Vec::new()))
            .unwrap_or_else(|problems| (Config::empty(dir, registries), problems));
        Ok(Self { path, doc, stored, note, config, unread })
    }

    /// The config to write when the search found `found`, or why the pins stay.
    fn pruned(self, found: Result<Pins, Unsearched>) -> Report {
        let Self { path, doc, stored, note, unread, .. } = self;
        let (doc, lines) = match (unread.is_empty(), found) {
            (true, Ok(found)) => dropped(doc, &stored, found),
            (true, Err(error)) => (doc, warned([Unpruned::Search(error)])),
            (false, _) => (doc, warned(unread.into_iter().map(Unpruned::Entry))),
        };
        Report {
            files: BTreeMap::from([(path, (doc.text().into_bytes(), None))]),
            lines: lines.into_iter().chain(note).collect(),
            ..Report::default()
        }
    }
}

/// `doc` with the pins `found`, each with its stored integrity when the
/// version is the same, and a line for each pin that is gone.
fn dropped(doc: SofiTomlMut, stored: &Pins, found: Pins) -> (SofiTomlMut, Vec<String>) {
    let keep = |(name, pin): (PackageName, Pin)| {
        let was = stored.get(&name).filter(|was| was.version == pin.version);
        (name, was.cloned().unwrap_or(pin))
    };
    let pins: Pins = found.into_iter().map(keep).collect();
    let lines =
        stored.diff(&pins).filter(PinDiff::is_removed).map(|change| change.to_string()).collect();
    (doc.with_pins(&pins), lines)
}

impl Resolvable for Removal {
    fn requirements(&self) -> Requirements {
        self.config.requirements().to_vec()
    }

    fn kept_preferences(&self) -> Preferences {
        self.config.pins().clone()
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}

/// Why the pins stay as they were: a warning, as the run did not fail.
#[derive(Debug, thiserror::Error)]
enum Unpruned {
    /// No version of a package fits, or a registry did not answer.
    #[error("warning: cannot prune the pins: {0}")]
    Search(Unsearched),
    /// An entry of the config file is broken; `sofi update` fails on it too.
    #[error("warning: cannot prune the pins: {0}")]
    Entry(Problem),
}

impl Unpruned {
    const fn help(&self) -> &'static str {
        match self {
            Self::Search(_) => "run sofi update",
            Self::Entry(_) => "fix the entry, then run sofi update",
        }
    }
}

/// The lines of the warnings, a warning and its help each.
fn warned(warnings: impl IntoIterator<Item = Unpruned>) -> Vec<String> {
    warnings
        .into_iter()
        .flat_map(|warning| [warning.to_string(), format!("help: {}", warning.help())])
        .collect()
}

/// The pins the search no longer found are dropped; a search that
/// failed drops none.
fn pruned(search: Result<Resolved<Removal>, (Removal, Unsearched)>) -> Report {
    match search {
        Ok(resolved) => {
            let (removal, resolution) = resolved.into_parts();
            removal.pruned(Ok(Pins::from(&resolution)))
        }
        Err((removal, error)) => removal.pruned(Err(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{failed, reported, requested, run},
        event::Verbosity,
        exchange::{Registry, Request, Responses},
        file::File,
        package::RegistryUrl,
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
lit = { version = \"^3\", output = \"lit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-aw==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xk\" }
";
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eA=="}}}}"#;
    const LIT_2: &str = r#"{"versions":{"2.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eA=="}}}}"#;

    fn remove(name: &str) -> Remove {
        Remove { name: name.to_owned(), config: "sofi.toml".into() }
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc` and, when given, what the registry says of `lit`.
    fn responses(
        config: &str,
        lit: Option<&str>,
    ) -> Result<Responses, Box<dyn core::error::Error>> {
        let found =
            File::Found { path: "sofi.toml".into(), bytes: config.as_bytes().to_vec(), mode: None };
        let registry = Registry { url: RegistryUrl::npmjs(), token: None };
        let name = "lit".parse::<PackageName>()?;
        let packument =
            lit.map(|text| ((name, registry), Ok(text.to_owned()))).into_iter().collect();
        Ok(Responses {
            read: [("sofi.toml".into(), Ok(found))].into_iter().collect(),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument,
            ..Responses::default()
        })
    }

    fn done(command: Remove, responses: &Responses) -> Option<Report> {
        reported(run(command, responses, Verbosity::Normal))
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(remove("kit"), &Responses::default(), Verbosity::Verbose);
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 1)));
    }

    #[test]
    fn the_pins_only_the_removed_entry_needed_go_and_the_others_keep_their_integrity() -> Fallible {
        let report = done(remove("kit"), &responses(CONFIG, Some(LIT))?).ok_or("not done")?;

        assert_eq!(
            report.lines,
            ["- kit 1.0.0", "kit.rs is no longer generated; delete it if unused"]
        );
        let (bytes, mode) = report.files.get(Path::new("sofi.toml")).ok_or("not written")?;
        let text = String::from_utf8(bytes.clone())?;
        assert!(text.contains("lit = { version = \"3.0.0\", integrity = \"sha512-b2xk\" }"));
        assert!(!text.contains("kit"));
        assert_eq!(*mode, None);
        Ok(())
    }

    #[test]
    fn a_search_that_fails_still_removes_the_entry_and_keeps_the_pins() -> Fallible {
        let report = done(remove("kit"), &responses(CONFIG, Some(LIT_2))?).ok_or("not done")?;

        assert_eq!(report.lines.len(), 3);
        assert!(report.lines.first().ok_or("no warning")?.starts_with("warning: cannot prune"));
        assert_eq!(report.lines.get(1).map(String::as_str), Some("help: run sofi update"));
        let (bytes, _) = report.files.get(Path::new("sofi.toml")).ok_or("not written")?;
        let text = String::from_utf8(bytes.clone())?;
        assert!(text.contains("kit = { version = \"1.0.0\", integrity = \"sha512-aw==\" }"));
        assert!(!text.contains("kit.rs"));
        Ok(())
    }

    #[test]
    fn another_broken_entry_stays_and_so_do_the_pins() -> Fallible {
        let broken = CONFIG.replace(
            "kit = { version = \"^1\", output = \"kit.rs\" }",
            "kit = { path = \"p\", version = \"^1\", output = \"kit.rs\" }",
        );

        let report = done(remove("lit"), &responses(&broken, None)?).ok_or("not done")?;

        assert_eq!(
            report.lines.get(1).map(String::as_str),
            Some("help: fix the entry, then run sofi update")
        );
        let (bytes, _) = report.files.get(Path::new("sofi.toml")).ok_or("not written")?;
        assert!(String::from_utf8(bytes.clone())?.contains("integrity = \"sha512-aw==\""));
        Ok(())
    }

    #[test]
    fn an_entry_that_is_not_there_names_those_that_are() -> Fallible {
        let round = run(remove("nope"), &responses(CONFIG, None)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot remove the library", "nope is not in [dependencies]"]
        );
        let known = Error::NotAnEntry {
            name: "nope".to_owned(),
            known: vec!["kit".to_owned(), "lit".to_owned()],
        };
        let help = miette::Diagnostic::help(&known).map(|help| help.to_string());
        assert_eq!(help, Some("the entries are kit, lit".to_owned()));
        Ok(())
    }

    #[test]
    fn a_config_without_entries_says_to_add_one() -> Fallible {
        let round = run(remove("kit"), &responses("", None)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        assert_eq!(error.to_string(), "cannot remove the library");
        let none = Error::NoEntries { name: "kit".to_owned() };
        let help = miette::Diagnostic::help(&none).map(|help| help.to_string());
        assert_eq!(help, Some("run sofi add <package> to add a library".to_owned()));
        Ok(())
    }
}
