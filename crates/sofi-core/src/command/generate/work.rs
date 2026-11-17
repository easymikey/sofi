//! What `sofi gen` asks of the generator and what it gets back. The generator
//! lives in another crate, so the plan asks the shell for the jobs it planned,
//! and what comes back is data: what each job would write, and the lines of what
//! went wrong, as the shell draws them.

use std::path::PathBuf;

pub use super::libraries::Library;
use crate::report::Format;

/// The editor data files a run writes, each from the elements of every job.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Editor {
    /// The VS Code `html.customData` file.
    pub vscode: Option<PathBuf>,
    /// The VS Code `css.customData` file.
    pub css: Option<PathBuf>,
}

/// The jobs of a config file, to be generated; the shell answers with an
/// [`Answer`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Asked {
    /// The config file the jobs come from.
    pub config: PathBuf,
    /// One per library, in the order of the config file.
    pub jobs: Vec<Library>,
    /// The editor files to produce; none when nothing is to be written.
    pub editor: Editor,
    /// How the lines of errors are drawn.
    pub format: Format,
}

/// What a note is about, which says when it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The generator skipped something of a manifest.
    Warned,
    /// A file in the output directory that sofi did not write.
    Kept,
}

/// One thing the generator found to do or to say for a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A file is to hold `new`; `old` is what it holds now, if it exists.
    Write {
        /// The file.
        path: PathBuf,
        /// What it holds now.
        old: Option<String>,
        /// What it should hold.
        new: String,
    },
    /// A file that sofi wrote and no longer generates.
    Remove {
        /// The file.
        path: PathBuf,
        /// What it holds now.
        old: String,
    },
    /// A warning, drawn by the shell.
    Note {
        /// What it is about.
        kind: Kind,
        /// Its lines.
        lines: Vec<String>,
    },
    /// The `[features]` table of a `features` layout.
    Features(String),
}

/// What the generator did with the jobs of an [`Asked`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The jobs cannot be run: the lines of every problem.
    Refused(Vec<String>),
    /// Each job planned: its effects, or the lines of what is wrong with it.
    Ran {
        /// One per job, in order.
        jobs: Vec<Result<Vec<Effect>, Vec<String>>>,
        /// The editor files with their text, or the lines of what is wrong.
        editor: Result<Vec<(PathBuf, String)>, Vec<String>>,
    },
}

/// A value that can be followed by `.generate()`: it names the jobs to run.
#[diagnostic::on_unimplemented(
    message = "`generate` needs jobs: `{Self}` names none",
    label = "this value has no jobs to generate",
    note = "implement `generate::Generations` for the value that knows its jobs"
)]
pub trait Generations {
    /// The jobs to run.
    fn asked(&self) -> Asked;
}
