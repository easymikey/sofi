//! `sofi lint`: custom elements in HTML and maud files against a manifest.
//! The generator knows the elements and the markup, so the checking is one
//! request the shell serves; the plan reads the files and says what came back.

use std::{io::ErrorKind, path::PathBuf};

use crate::{
    codegen::RenameRule,
    command::Command,
    elements::{Check, FileMarkupError, Source, Syntax},
    file::{self, Cause, Paths},
    plan::{
        Plan, Project,
        answer::{Linted, Read},
    },
    report::{ExitStatus, Format, IntoReport, Report},
};

/// Finds unknown custom elements in HTML and maud files.
#[derive(Debug, Clone, clap::Args)]
pub struct Lint {
    /// The custom-elements.json the markup uses
    #[arg(long, value_name = "PATH")]
    pub manifest: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long)]
    pub types: Option<PathBuf>,
    /// Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag
    #[arg(long, value_name = "FROM=TO")]
    pub rename: Vec<RenameRule>,
    /// How errors are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
    /// HTML files, and `.rs` files whose maud `html! { … }` blocks are checked
    #[arg(required = true)]
    pub files: Vec<PathBuf>,
}

impl Command for Lint {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //            pure:   the flags are the first value
            .read() //                 effect: the files to check
            .try_map(checked) //       pure:   Read<Lint> -> Check
            .lint() //                 effect: the generator checks them
            .report() //               pure:   Linted -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

impl Paths for Lint {
    fn paths(&self) -> Vec<PathBuf> {
        self.files.clone()
    }
}

/// Why the markup cannot be checked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A file to check cannot be read: its words are the file's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Unreadable(#[from] file::Error),
}

/// What to check: the files read, each with the markup it holds.
fn checked(read: Read<Lint>) -> Result<Check, Error> {
    let (Lint { manifest, types, rename, .. }, files) = read.into_parts();
    let sources = files
        .into_iter()
        .map(|file| file.found().map_err(unreadable))
        .map(|found| found.map(|(path, text)| Source { syntax: Syntax::of(&path), path, text }))
        .collect::<Result<_, _>>()?;
    Ok(Check { manifest, types, rename, sources })
}

/// A file that is missing or not text cannot be read, as `std::fs::read_to_string` says.
fn unreadable(error: file::Error) -> file::Error {
    match error {
        file::Error::Missing { path } => file::Error::Read { path, cause: Cause::NOT_FOUND },
        file::Error::NotText { path } => {
            file::Error::Read { path, cause: Cause::from(ErrorKind::InvalidData) }
        }
        other @ (file::Error::Read { .. }
        | file::Error::Write { .. }
        | file::Error::Symlink { .. }
        | file::Error::NotToml { .. }
        | file::Error::BothConfigs { .. }
        | file::Error::Uncached { .. }) => other,
    }
}

/// A error as `--format json` prints it.
#[derive(serde::Serialize)]
struct Line<'a> {
    kind: &'static str,
    #[serde(rename = "file")]
    path: &'a std::path::Path,
    #[serde(rename = "line")]
    at: usize,
    tag: &'a str,
    message: &'a str,
}

/// `error` as one line of `format`.
fn shown(found: &FileMarkupError, format: Format) -> String {
    let FileMarkupError { file, error } = found;
    match format {
        Format::Text => format!("{}:{}: {error}", file.display(), error.line()),
        // A line of text always serializes.
        Format::Json => serde_json::to_string(&Line {
            kind: "finding",
            path: file,
            at: error.line(),
            tag: error.tag().as_str(),
            message: &error.to_string(),
        })
        .into_iter()
        .collect(),
    }
}

/// A line per error, and drift when there is one: nothing is written.
impl IntoReport for Linted {
    fn report(self, format: Format) -> Report {
        let lines: Vec<String> = self.errors().iter().map(|error| shown(error, format)).collect();
        let status = lines.first().map(|_| ExitStatus::Failure).unwrap_or(ExitStatus::Success);
        Report { lines, status, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{failed, reported, requested, run},
        elements::MarkupError,
        event::Verbosity,
        exchange::{Request, Responses},
        file::File,
    };
    use alloc::collections::BTreeMap;
    use rstest::rstest;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    fn lint(format: Format) -> Lint {
        Lint {
            manifest: "button.json".into(),
            types: None,
            rename: Vec::new(),
            format,
            files: vec!["page.html".into()],
        }
    }

    fn check() -> Check {
        let source = Source {
            path: "page.html".into(),
            text: "<sl-buton>".to_owned(),
            syntax: Syntax::Html,
        };
        Check {
            manifest: "button.json".into(),
            types: None,
            rename: Vec::new(),
            sources: vec![source],
        }
    }

    fn responses(read: File) -> Result<Responses, Box<dyn core::error::Error>> {
        let error = FileMarkupError {
            file: "page.html".into(),
            error: MarkupError::UnknownElement {
                line: 13,
                tag: "sl-buton".parse()?,
                suggestion: Some("sl-button".to_owned()),
            },
        };
        Ok(Responses {
            read: [("page.html".into(), Ok(read))].into_iter().collect(),
            lint: [(check(), Ok(vec![error]))].into_iter().collect(),
            ..Responses::default()
        })
    }

    fn page() -> File {
        File::Found { path: "page.html".into(), bytes: b"<sl-buton>".to_vec(), mode: None }
    }

    #[test]
    fn the_files_are_read_before_the_generator_is_asked() -> Fallible {
        let first = run(lint(Format::Text), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(first), Some((Request::Reads(vec!["page.html".into()]), 0)));

        let unchecked = Responses { lint: BTreeMap::new(), ..responses(page())? };
        let round = run(lint(Format::Text), &unchecked, Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Lint(check()), 0)));
        Ok(())
    }

    #[rstest]
    #[case::text(
        Format::Text,
        &["page.html:13: unknown element <sl-buton> (did you mean <sl-button>?)"]
    )]
    #[case::json(
        Format::Json,
        &[
            r#"{"kind":"finding","file":"page.html","line":13,"tag":"sl-buton","message":"unknown element <sl-buton> (did you mean <sl-button>?)"}"#
        ]
    )]
    fn a_error_is_a_line_and_drift_in_either_format(
        #[case] format: Format,
        #[case] lines: &[&str],
    ) -> Fallible {
        let report = reported(run(lint(format), &responses(page())?, Verbosity::Normal))
            .ok_or("not done")?;

        assert_eq!(
            (report.lines, report.status),
            (lines.iter().map(ToString::to_string).collect(), ExitStatus::Failure)
        );
        Ok(())
    }

    #[test]
    fn a_clean_page_is_silent() -> Fallible {
        let answered = Responses {
            lint: [(check(), Ok(Vec::new()))].into_iter().collect(),
            ..responses(page())?
        };

        let report =
            reported(run(lint(Format::Text), &answered, Verbosity::Normal)).ok_or("not done")?;

        assert_eq!(report.lines, [""; 0]);
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }

    #[test]
    fn a_missing_file_cannot_be_read() -> Fallible {
        let missing = File::Missing { path: "page.html".into() };
        let round = run(lint(Format::Text), &responses(missing)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot read page.html", "No such file or directory (os error 2)"]
        );
        Ok(())
    }
}
