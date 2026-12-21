//! `sofi diff`: the element changes between two manifests. The generator
//! runs in the shell: the plan asks for the changes from the old manifest to
//! the new one and gets them back as data.

use std::path::PathBuf;

use sofi_types::{codegen::TagGlob, diff::Magnitude, package_name::PackageName};

use crate::{
    command::Command,
    elements::{self, Kept, Manifest, ManifestComparison, ManifestComparisons, Selection},
    plan::{Plan, Project, answer::ComparedManifests},
    report::{ExitStatus, Format, IntoReport, Report},
};

/// Why two manifests cannot be compared.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `--only` and `--except` keep no element of either manifest.
    #[error("no element of {} or {} is kept", old.display(), new.display())]
    #[diagnostic(code(SOFI0511), help("check --only and --except"))]
    NothingKept {
        /// The manifest before the change.
        old: PathBuf,
        /// The manifest after the change.
        new: PathBuf,
    },
    /// A manifest cannot be read or compared.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Compare(Box<elements::Error>),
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
    pub only: Vec<TagGlob>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    pub except: Vec<TagGlob>,
    /// How changes are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Diff {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                       pure:   the flags
            .compare_manifests() //               effect: the changes from the old manifest to the new
            .try_map(Changes::from_comparison) // pure:   ComparedManifests<Diff> -> Changes
            .report() //                          pure:   Changes -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl ManifestComparisons for Diff {
    fn comparisons(&self) -> Vec<ManifestComparison> {
        vec![ManifestComparison {
            after: Manifest::File(self.new.clone()),
            before: Box::new(Manifest::File(self.old.clone())),
            selection: Box::new(Selection {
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
    fn from_comparison(compared: ComparedManifests<Diff>) -> Result<Self, Error> {
        let (Diff { old, new, .. }, diffs) = compared.into_parts();
        let diffs = diffs
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| Error::Compare(Box::new(error)))?;
        let kept = diffs.iter().any(|diff| diff.kept == Kept::Elements);
        kept.then(|| Self { changes: diffs.into_iter().flat_map(|diff| diff.changes).collect() })
            .ok_or(Error::NothingKept { old, new })
    }
}

/// A change as `--format json` prints it.
/// The same element change record for `diff` and `update`.
pub(in crate::command) fn change_json(
    change: &elements::Change,
    package: Option<&PackageName>,
) -> String {
    #[derive(serde::Serialize)]
    struct Line<'a> {
        kind: &'static str,
        magnitude: &'static str,
        tag: &'a str,
        change: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        package: Option<&'a PackageName>,
    }

    let magnitude = match change.magnitude {
        Magnitude::Major => "major",
        Magnitude::Minor => "minor",
    };
    serde_json::json!(Line {
        kind: "change",
        magnitude,
        tag: change.tag.as_str(),
        change: &change.message,
        package,
    })
    .to_string()
}

impl IntoReport for Changes {
    fn report(self, format: Format) -> Report {
        let line = |change: &elements::Change| match format {
            Format::Text => change.to_string(),
            Format::Json => change_json(change, None),
        };
        let breaking = self.changes.iter().find(|change| change.magnitude == Magnitude::Major);
        let status = breaking.map(|_| ExitStatus::Failure).unwrap_or(ExitStatus::Success);
        Report { lines: self.changes.iter().map(line).collect(), status, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi_types::{
        diff::{Change, Magnitude},
        element::InvalidTagName,
    };

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run},
        command::diff::Diff,
        elements::{
            self, Kept, Manifest, ManifestComparison, ManifestComparisons, ManifestDiff, Selection,
        },
        error,
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        report::{ExitStatus, Format},
    };

    fn diff(only: &[&str]) -> Diff {
        Diff {
            old: "old.json".into(),
            new: "new.json".into(),
            types: None,
            only: only.iter().flat_map(|glob| glob.parse()).collect(),
            except: Vec::new(),
            format: Format::Text,
        }
    }

    fn change(magnitude: Magnitude, tag: &str, message: &str) -> Result<Change, InvalidTagName> {
        Ok(Change { magnitude, tag: tag.parse()?, message: message.to_owned() })
    }

    /// The answers to the one request of `diff`.
    fn diff_responses(diff: &Diff, result: &Result<ManifestDiff, elements::Error>) -> Responses {
        let manifest_diffs =
            diff.comparisons().into_iter().map(|comparison| (comparison, result.clone())).collect();
        Responses { manifest_diffs, ..Responses::default() }
    }

    fn manifest_diff(kept: Kept, changes: Vec<Change>) -> ManifestDiff {
        ManifestDiff { after: Manifest::File("new.json".into()), changes, kept }
    }

    #[test]
    fn the_selection_and_both_manifests_go_to_the_generator() -> TestResult {
        let round = run(diff(&["x-*"]), &Responses::default(), Verbosity::Normal);
        let (requests, _) = pending_requests(round).ok_or("no request")?;
        let expected = ManifestComparison {
            after: Manifest::File("new.json".into()),
            before: Box::new(Manifest::File("old.json".into())),
            selection: Box::new(Selection { only: vec!["x-*".parse()?], ..Selection::default() }),
        };
        assert_eq!(requests, Requests::from([Request::CompareManifests(expected)]));
        Ok(())
    }

    #[rstest]
    #[case::removed_is_breaking(
        Format::Text,
        &[(Magnitude::Major, "x-a", "element removed"), (Magnitude::Minor, "x-b", "element added")],
        &["major <x-a> element removed", "minor <x-b> element added"],
        ExitStatus::Failure
    )]
    #[case::additive_json(
        Format::Json,
        &[(Magnitude::Minor, "x-new", "element added")],
        &[r#"{"kind":"change","magnitude":"minor","tag":"x-new","change":"element added"}"#],
        ExitStatus::Success
    )]
    fn a_removed_element_is_breaking_and_an_added_one_is_not(
        #[case] format: Format,
        #[case] changes: &[(Magnitude, &str, &str)],
        #[case] lines: &[&str],
        #[case] status: ExitStatus,
    ) -> TestResult {
        let changes = changes
            .iter()
            .map(|(magnitude, tag, message)| change(*magnitude, tag, message))
            .collect::<Result<Vec<_>, _>>()?;
        let command = Diff { format, ..diff(&[]) };
        let responses = diff_responses(&command, &Ok(manifest_diff(Kept::Elements, changes)));
        let report = round_report(run(command, &responses, Verbosity::Normal)).ok_or("not done")?;
        assert_eq!(
            (report.lines, report.status),
            (lines.iter().map(ToString::to_string).collect(), status)
        );
        Ok(())
    }

    #[test]
    fn a_selection_that_keeps_nothing_names_both_manifests_and_the_flags() -> TestResult {
        let responses =
            diff_responses(&diff(&["typo-*"]), &Ok(manifest_diff(Kept::Nothing, Vec::new())));
        let round = run(diff(&["typo-*"]), &responses, Verbosity::Normal);
        let error = round_error(round).ok_or("did not fail")?;
        assert_eq!(error.to_string(), "no element of old.json or new.json is kept");
        assert_eq!(miette::Diagnostic::code(&error).ok_or("missing code")?.to_string(), "SOFI0511");
        let help = miette::Diagnostic::help(&error).map(|help| help.to_string());
        assert_eq!(help.as_deref(), Some("check --only and --except"));
        Ok(())
    }

    #[test]
    fn diff_propagates_the_manifest_error() -> TestResult {
        let missing = elements::Error::NoElements { manifest: Manifest::File("old.json".into()) };
        let responses = diff_responses(&diff(&[]), &Err(missing));
        let round = run(diff(&[]), &responses, Verbosity::Normal);
        let error = round_error(round).ok_or("did not fail")?;
        assert!(matches!(error, error::Error::Command(_)), "{error:?}");
        assert_eq!(error.to_string(), "old.json has no custom elements");
        Ok(())
    }
}
