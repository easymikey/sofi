//! What a plan wants done and said. The last step of every command turns its
//! value into a [`Report`]; the shell applies it.

use alloc::{collections::BTreeMap, sync::Arc};
use std::path::{Path, PathBuf};

use crate::{codegen::Errors, elements, package_name::PackageName};

/// Something a run says to the person that is not a failure; the shell draws
/// it.
///
/// # Examples
///
/// ```
/// # use sofi_core::{elements::{Error, Manifest}, package_name::PackageName, report::Warning};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let why = Error::NoElements { manifest: Manifest::File("m.json".into()) };
/// let warning = Warning::NotCompared { name: "lit".parse::<PackageName>()?, why };
/// assert_eq!(warning.to_string(), "cannot compare the elements of lit");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
#[diagnostic(severity(Warning))]
pub enum Warning {
    /// The elements of a dependency were not compared; the pins are updated anyway.
    #[error("cannot compare the elements of {name}")]
    NotCompared {
        /// The dependency.
        name: PackageName,
        /// Why its elements are not known.
        #[source]
        #[diagnostic_source]
        why: elements::Error,
    },
}

/// How a run ended: the worst of its parts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExitStatus {
    /// Nothing to flag: exit code 0.
    #[default]
    Success,
    /// Drift under `--check`, a breaking change, a lint error: exit code 1.
    Failure,
    /// A part of the run failed, and said why on stderr; the other parts were
    /// done: exit code 2.
    Error,
}

impl From<ExitStatus> for std::process::ExitCode {
    fn from(status: ExitStatus) -> Self {
        match status {
            ExitStatus::Success => Self::SUCCESS,
            ExitStatus::Failure => Self::from(1),
            ExitStatus::Error => Self::from(2),
        }
    }
}

/// The precondition for publishing a project file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected {
    /// Match the command's original read, including missing vs empty and the file mode.
    OriginalRead,
    /// Create only: the destination name must still be free at publication.
    Missing,
}

/// What a run wants done and said, as data: nothing here has happened yet.
///
/// # Examples
///
/// ```
/// # use sofi_core::report::{Report, ExitStatus};
/// let report = Report { lines: vec!["done".to_owned()], ..Report::default() };
/// assert_eq!(report.lines.len(), 1);
/// ```
#[derive(Debug, Clone, Default)]
#[must_use = "a report is only data: the shell applies it"]
pub struct Report {
    /// Each path to its new whole content, and the Unix mode to give it
    /// (`None`: what the platform gives a new file, or the mode it has).
    pub files: BTreeMap<PathBuf, (Vec<u8>, Option<u32>)>,
    /// Edits in `files` conditional on the original `Responses::read` snapshot at
    /// the same path. Publication order is config first, then its companions.
    pub project_edits: Vec<(PathBuf, Expected)>,
    /// The output and vendor directories of the run: the shell refuses to write
    /// a file of `files` below one of them through a symbolic link.
    pub generated_under: Vec<PathBuf>,
    /// The files to delete.
    pub removed: Vec<PathBuf>,
    /// Lines for stdout.
    pub lines: Vec<String>,
    /// Lines for stderr.
    pub stderr: Vec<String>,
    /// The generator's errors, which the shell draws on stderr after its lines.
    pub errors: Vec<Arc<Errors>>,
    /// What the shell says after the lines, in its own way.
    pub warnings: Vec<Warning>,
    /// How the run ended.
    pub status: ExitStatus,
}

impl Report {
    /// One config write for the shell to apply against the document it read.
    pub(crate) fn config_edit(path: PathBuf, text: String) -> Self {
        Self {
            project_edits: vec![(path.clone(), Expected::OriginalRead)],
            files: BTreeMap::from([(path, (text.into_bytes(), None))]),
            ..Self::default()
        }
    }

    /// The same report with nothing written: each file becomes a line, in
    /// path order, that says it would have been written, in `format` as every
    /// other line.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::report::{Format, Report, ExitStatus};
    /// let files = [("a.rs".into(), (vec![1], None))].into_iter().collect();
    /// let report = Report { files, lines: vec!["done".to_owned()], ..Report::default() };
    /// let preview = report.preview(Format::Text);
    /// assert_eq!(preview.lines, ["would write a.rs", "done"]);
    /// assert!(preview.files.is_empty());
    /// ```
    pub fn preview(self, format: Format) -> Self {
        let previews = self.files.keys().map(|path| would_write(path, format));
        Self {
            lines: previews.chain(self.lines.iter().cloned()).collect(),
            files: BTreeMap::new(),
            project_edits: Vec::new(),
            ..self
        }
    }
}

/// The line that says `path` would have been written, in `format`.
fn would_write(path: &Path, format: Format) -> String {
    match format {
        Format::Text => format!("would write {}", path.display()),
        Format::Json => {
            serde_json::json!({ "kind": "would-write", "path": path.display().to_string() })
                .to_string()
        }
    }
}

/// A value a plan may be reported from.
#[diagnostic::on_unimplemented(
    message = "`report` needs a report: `{Self}` has none",
    label = "this says nothing of what to write or print",
    note = "`.report()` goes once, last, on a value with `impl IntoReport`"
)]
pub trait IntoReport {
    /// What the value wants written and said; its lines in `format`, the
    /// `--format` of the command, which the plan keeps and hands over.
    fn report(self, format: Format) -> Report;
}

/// A report reports itself.
impl IntoReport for Report {
    fn report(self, _: Format) -> Report {
        self
    }
}

/// What becomes of the changes of a report. `--dry-run` is `Preview`.
///
/// # Examples
///
/// ```
/// # use sofi_core::report::Write;
/// assert_eq!(Write::from(true), Write::Preview);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// Write the files.
    Apply,
    /// Say what would be written, write nothing.
    Preview,
}

/// The flag `--dry-run`, as clap sets it.
impl From<bool> for Write {
    fn from(dry: bool) -> Self {
        // A one-field tuple: `match dry { true => .. }` is `match_bool`, `if` is a nested block.
        match (dry,) {
            (true,) => Self::Preview,
            (false,) => Self::Apply,
        }
    }
}

/// How lines for a program or a person are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum Format {
    /// Human-readable lines.
    Text,
    /// One JSON object per line.
    Json,
}
