//! `sofi diff`: the element changes between two manifests. The generator
//! runs in the shell: the plan asks for the changes from the old manifest to
//! the new one and gets them back as data.

use std::path::PathBuf;

use crate::{
    command::Command,
    elements::{self, Kept, Magnitude, Manifest, Manifests, Request, Selection},
    plan::answer::Described,
    plan::{Plan, Project},
    report::{ExitStatus, Format, IntoReport, Report},
};

/// Why two manifests cannot be compared.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `--only` and `--except` keep no element of either manifest.
    #[error("no element of {} or {} is kept", old.display(), new.display())]
    #[diagnostic(help("check --only and --except"))]
    NothingKept {
        /// The manifest before the change.
        old: PathBuf,
        /// The manifest after the change.
        new: PathBuf,
    },
    /// A manifest cannot be read or described.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Describe(Box<elements::Error>),
}

/// Compares the elements of two manifests.
#[derive(Debug, Clone, clap::Args)]
pub struct Diff {
    /// The custom-elements.json before the change
    pub old: PathBuf,
    /// The custom-elements.json after the change
    pub new: PathBuf,
    /// Directory both manifests' module paths are relative to, searched for `.d.ts` files [default: none]
    #[arg(long)]
    pub types: Option<PathBuf>,
    /// Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    pub only: Vec<String>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    pub except: Vec<String>,
    /// How changes are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Diff {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                     pure:   the flags
            .describe() //                      effect: the changes from the old manifest to the new
            .try_map(Changes::of) //            pure:   Described<Diff> -> Changes
            .report() //                        pure:   Changes -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl Manifests for Diff {
    fn requests(&self) -> Vec<Request> {
        vec![Request {
            manifest: Manifest::File(self.new.clone()),
            since: Box::new(Manifest::File(self.old.clone())),
            select: Box::new(Selection {
                types: self.types.clone(),
                only: self.only.clone(),
                except: self.except.clone(),
            }),
        }]
    }
}

/// What changed between the two manifests, at least one of which keeps an
/// element.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Changes {
    changes: Vec<elements::Change>,
}

impl Changes {
    /// A side without elements is an empty side, not an error: an element may
    /// exist on the other side only. Two empty sides compare nothing.
    fn of(described: Described<Diff>) -> Result<Self, Error> {
        let (Diff { old, new, .. }, modules) = described.into_parts();
        let modules = modules
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| Error::Describe(Box::new(error)))?;
        let kept = modules.iter().any(|module| module.kept == Kept::Elements);
        kept.then(|| Self {
            changes: modules.into_iter().flat_map(|module| module.changes).collect(),
        })
        .ok_or(Error::NothingKept { old, new })
    }
}

/// A change as `--format json` prints it.
fn json(change: &elements::Change) -> String {
    let magnitude = match change.magnitude {
        Magnitude::Major => "major",
        Magnitude::Minor => "minor",
    };
    serde_json::json!({
        "kind": "change",
        "magnitude": magnitude,
        "tag": change.tag,
        "change": change.message,
    })
    .to_string()
}

impl IntoReport for Changes {
    fn report(self, format: Format) -> Report {
        let line = |change: &elements::Change| match format {
            Format::Text => change.to_string(),
            Format::Json => json(change),
        };
        let breaking = self.changes.iter().find(|change| change.magnitude == Magnitude::Major);
        let verdict = breaking.map(|_| ExitStatus::Failure).unwrap_or(ExitStatus::Success);
        Report { lines: self.changes.iter().map(line).collect(), verdict, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{failed, reported, requested, run},
        elements::{Change, Module, Tag},
        error::Error as Failure,
        event::Verbosity,
        exchange::Responses,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    fn diff(only: &[&str]) -> Diff {
        Diff {
            old: "old.json".into(),
            new: "new.json".into(),
            types: None,
            only: only.iter().map(|glob| (*glob).to_owned()).collect(),
            except: Vec::new(),
            format: Format::Text,
        }
    }

    fn change(magnitude: Magnitude, tag: &str, message: &str) -> Change {
        Change { magnitude, tag: Tag(tag.to_owned()), message: message.to_owned() }
    }

    /// The answers to the one request of `diff`.
    fn answered(diff: &Diff, answer: &Result<Module, elements::Error>) -> Responses {
        let describe =
            diff.requests().into_iter().map(|request| (request, answer.clone())).collect();
        Responses { describe, ..Responses::default() }
    }

    fn module(kept: Kept, changes: Vec<Change>) -> Module {
        Module { manifest: Manifest::File("new.json".into()), changes, kept }
    }

    #[test]
    fn the_selection_and_both_manifests_go_to_the_generator() -> Fallible {
        let round = run(diff(&["x-*"]), &Responses::default(), Verbosity::Normal);
        let (request, _) = requested(round).ok_or("no request")?;
        let wanted = Request {
            manifest: Manifest::File("new.json".into()),
            since: Box::new(Manifest::File("old.json".into())),
            select: Box::new(Selection { only: vec!["x-*".to_owned()], ..Selection::default() }),
        };
        assert_eq!(request, crate::Request::Describe(wanted));
        Ok(())
    }

    #[test]
    fn a_removed_element_is_breaking_and_an_added_one_is_not() -> Fallible {
        let changes = vec![
            change(Magnitude::Major, "x-a", "element removed"),
            change(Magnitude::Minor, "x-b", "element added"),
        ];
        let responses = answered(&diff(&[]), &Ok(module(Kept::Elements, changes)));
        let report = reported(run(diff(&[]), &responses, Verbosity::Normal)).ok_or("not done")?;
        assert_eq!(report.lines, ["major <x-a> element removed", "minor <x-b> element added"]);
        assert_eq!(report.verdict, ExitStatus::Failure);
        Ok(())
    }

    #[test]
    fn additive_changes_alone_are_clean_and_json_has_one_object_per_change() -> Fallible {
        let changes = vec![change(Magnitude::Minor, "x-new", "element added")];
        let json = Diff { format: Format::Json, ..diff(&[]) };
        let responses = answered(&json, &Ok(module(Kept::Elements, changes)));
        let report = reported(run(json, &responses, Verbosity::Normal)).ok_or("not done")?;
        assert_eq!(
            report.lines,
            [r#"{"kind":"change","magnitude":"minor","tag":"x-new","change":"element added"}"#]
        );
        assert_eq!(report.verdict, ExitStatus::Success);
        Ok(())
    }

    #[test]
    fn a_selection_that_keeps_nothing_names_both_manifests_and_the_flags() -> Fallible {
        let responses = answered(&diff(&["typo-*"]), &Ok(module(Kept::Nothing, Vec::new())));
        let round = run(diff(&["typo-*"]), &responses, Verbosity::Normal);
        let error = failed(round).ok_or("did not fail")?;
        assert_eq!(error.to_string(), "no element of old.json or new.json is kept");
        let help = miette::Diagnostic::help(&error).map(|help| help.to_string());
        assert_eq!(help.as_deref(), Some("check --only and --except"));
        Ok(())
    }

    #[test]
    fn a_manifest_that_cannot_be_described_fails_with_its_own_words() -> Fallible {
        let missing = elements::Error::NoElements { manifest: Manifest::File("old.json".into()) };
        let responses = answered(&diff(&[]), &Err(missing));
        let round = run(diff(&[]), &responses, Verbosity::Normal);
        let error = failed(round).ok_or("did not fail")?;
        assert!(matches!(error, Failure::Command(_)), "{error:?}");
        assert_eq!(error.to_string(), "old.json has no custom elements");
        Ok(())
    }
}
