//! `sofi gen` from the config file: its jobs are planned here, the generator
//! runs in the shell, and the report is made here from what it answers.

mod libraries;
pub(crate) mod work;

use std::path::{Path, PathBuf};

pub(crate) use libraries::Error;
use work::{Answer, Asked, Editor, Effect, Generations, Kind};

use crate::{
    command::Command,
    config::{Backend, Layout, RenameRule},
    plan::{Plan, Project, answer::Generated},
    report::{ExitStatus, Format, Report},
};

/// Writes the Rust modules of each job, and the editor custom data.
// `-q` is the global flag of `app::Cli`: here it would be a second `-q`.
#[derive(Debug, Clone, clap::Args)]
pub struct Generate {
    /// Paths to custom-elements.json files; none generates every `[dependencies]` entry of the config file
    #[arg(requires = "output")]
    pub manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest
    #[arg(short, long, help_heading = "Output")]
    pub output: Option<PathBuf>,
    /// What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
    #[arg(long, value_enum, help_heading = "Output")]
    pub backend: Option<Backend>,
    /// How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
    #[arg(long, value_enum, help_heading = "Output")]
    pub layout: Option<Layout>,
    /// With `--layout features`, print the `[features]` table for Cargo.toml
    #[arg(long, help_heading = "Output")]
    pub print_features: bool,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, help_heading = "Output")]
    pub types: Option<PathBuf>,
    /// Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub only: Vec<String>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub except: Vec<String>,
    /// Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). Repeatable, the first rule that matches renames the tag; Rust names keep the original tag
    #[arg(long, value_name = "FROM=TO", help_heading = "Select elements")]
    pub rename: Vec<RenameRule>,
    /// The config file read when no manifests are given. Each `[dependencies]` entry is keyed by its npm package name and takes the keys `path` (the library folder) or `version` (an npm range, for a registry package), `output` (required), `types`, `backend`, `layout` (as the flags), `only` and `except` (lists of globs) and `rename` (a list of `FROM=TO`)
    #[arg(long, value_name = "PATH", default_value = "sofi.toml", help_heading = "Config")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with a diff for each output that differs from the generated code
    #[arg(long, help_heading = "Report")]
    pub check: bool,
    /// How diagnostics and drift are printed on stderr: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text, help_heading = "Report")]
    pub format: Format,
    /// Also write VS Code `html.customData` JSON for the elements to this file
    #[arg(long, value_name = "PATH", help_heading = "Editor data")]
    pub vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file
    #[arg(long, value_name = "PATH", help_heading = "Editor data")]
    pub css_data: Option<PathBuf>,
    /// The package cache to read dependency types from; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
    /// The global `-q`, which `execute` copies in: it is no flag of this command.
    #[arg(skip)]
    pub quiet: bool,
}

/// What of the flags the report needs.
#[derive(Debug, Clone, Copy)]
struct Run {
    check: bool,
    quiet: bool,
    features: bool,
    format: Format,
}

/// The jobs, asked of the generator, and how to report what it says.
#[derive(Debug)]
struct Planned {
    asked: Asked,
    run: Run,
}

impl Generations for Planned {
    fn asked(&self) -> Asked {
        self.asked.clone()
    }
}

impl Command for Generate {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let run = Run {
            check: self.check,
            quiet: self.quiet,
            features: self.print_features,
            format: self.format,
        };
        // Under `--check` nothing is written, editor data included.
        let editor = Editor {
            vscode: self.vscode_data.clone().filter(|_| !self.check),
            css: self.css_data.clone().filter(|_| !self.check),
        };
        let config = self.config.clone();
        self.libraries(project) //                  pure and effects: the jobs of the config file
            .map(move |jobs| Planned {
                asked: Asked { config, jobs, editor, format: run.format },
                run,
            }) //                              pure:   the jobs, asked of the generator
            .generate() //                      effect: what each job would write
            .map(reported) //                   pure:   Generated<Planned> -> Report
            .report()
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// The report of what the generator answered.
fn reported(generated: Generated<Planned>) -> Report {
    let (Planned { run, .. }, answer) = generated.into_parts();
    match answer {
        Answer::Refused(lines) => failed(lines),
        Answer::Ran { jobs, editor } => {
            let editor = match editor {
                Ok(files) => Report {
                    files: files
                        .into_iter()
                        .map(|(path, text)| (path, (text.into_bytes(), None)))
                        .collect(),
                    ..Report::default()
                },
                Err(lines) => failed(lines),
            };
            let each = jobs.into_iter().map(|job| match job {
                Ok(effects) => of_effects(run, &effects),
                Err(lines) => failed(lines),
            });
            each.chain([editor]).fold(Report::default(), joined)
        }
    }
}

/// A part that failed and said why.
fn failed(lines: Vec<String>) -> Report {
    Report { stderr: lines, verdict: ExitStatus::Error, ..Report::default() }
}

/// Both reports in one: the second after the first, the verdict the worse.
fn joined(first: Report, second: Report) -> Report {
    Report {
        files: first.files.into_iter().chain(second.files).collect(),
        removed: [first.removed, second.removed].concat(),
        lines: [first.lines, second.lines].concat(),
        stderr: [first.stderr, second.stderr].concat(),
        warnings: [first.warnings, second.warnings].concat(),
        verdict: first.verdict.max(second.verdict),
    }
}

/// What one job's `effects` write and say: under `--check` nothing is done and
/// the changes are drift.
fn of_effects(run: Run, effects: &[Effect]) -> Report {
    let drift = effects.iter().any(|effect| match effect {
        Effect::Write { .. } | Effect::Remove { .. } => true,
        Effect::Note { .. } | Effect::Features(_) => false,
    });
    let files = effects.iter().filter_map(|effect| match effect {
        Effect::Write { path, new, .. } if !run.check => {
            Some((path.clone(), (new.clone().into_bytes(), None)))
        }
        Effect::Write { .. }
        | Effect::Remove { .. }
        | Effect::Note { .. }
        | Effect::Features(_) => None,
    });
    let removed = effects.iter().filter_map(|effect| match effect {
        Effect::Remove { path, .. } if !run.check => Some(path.clone()),
        Effect::Write { .. }
        | Effect::Remove { .. }
        | Effect::Note { .. }
        | Effect::Features(_) => None,
    });
    Report {
        files: files.collect(),
        removed: removed.collect(),
        lines: effects.iter().filter_map(|effect| table_of(run, effect)).collect(),
        stderr: effects.iter().flat_map(|effect| told(run, effect)).collect(),
        verdict: if run.check && drift { ExitStatus::Failure } else { ExitStatus::Success },
        ..Report::default()
    }
}

/// The `[features]` table, when it is asked for.
fn table_of(run: Run, effect: &Effect) -> Option<String> {
    match effect {
        Effect::Features(table) if run.features => Some(table.clone()),
        Effect::Features(_)
        | Effect::Write { .. }
        | Effect::Remove { .. }
        | Effect::Note { .. } => None,
    }
}

/// The lines of stderr for `effect`: the diff of a change under `--check`, a
/// note unless `-q` hides it.
fn told(run: Run, effect: &Effect) -> Vec<String> {
    match effect {
        Effect::Write { path, old, new } if run.check => {
            changed(run.format, path, old.as_deref().unwrap_or_default(), new)
        }
        Effect::Remove { path, old } if run.check => match run.format {
            Format::Json => json(&Line::Remove { path }),
            Format::Text => changed(Format::Text, path, old, ""),
        },
        Effect::Note { kind, lines } if shown(run, *kind) => lines.clone(),
        Effect::Write { .. }
        | Effect::Remove { .. }
        | Effect::Note { .. }
        | Effect::Features(_) => Vec::new(),
    }
}

/// Whether a note of `kind` is told: never under `-q`; a kept file only when
/// files are written.
const fn shown(run: Run, kind: Kind) -> bool {
    match kind {
        Kind::Warned => !run.quiet,
        Kind::Kept => !run.quiet && !run.check,
    }
}

/// A change as one JSON line.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Line<'a> {
    /// A file written, or due under `--check`, as a unified diff.
    Write { path: &'a Path, diff: String },
    /// A file removed, or due to be.
    Remove { path: &'a Path },
}

fn json(line: &Line<'_>) -> Vec<String> {
    serde_json::to_string(line).into_iter().collect()
}

/// The change of `path` from `old` to `new`: the first 40 diff lines as
/// text, the whole diff as one JSON line.
fn changed(format: Format, path: &Path, old: &str, new: &str) -> Vec<String> {
    match format {
        Format::Json => json(&Line::Write { path, diff: diff(path, old, new) }),
        Format::Text => diff(path, old, new).lines().take(40).map(str::to_owned).collect(),
    }
}

/// The unified diff from `old` to `new` of `path`.
fn diff(path: &Path, old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .header(&path.display().to_string(), "generated")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: Run = Run { check: false, quiet: false, features: false, format: Format::Text };

    fn write() -> Effect {
        Effect::Write { path: "a.rs".into(), old: None, new: "new\n".into() }
    }

    #[test]
    fn the_features_table_is_a_line_of_stdout_only_when_asked() {
        let table = Effect::Features("[features]".into());

        assert_eq!(table_of(Run { features: true, ..RUN }, &table).as_deref(), Some("[features]"));
        assert_eq!(table_of(RUN, &table), None);
    }

    #[test]
    fn a_failed_job_does_not_keep_the_others_from_being_written() {
        let report = joined(failed(vec!["  x cannot place".into()]), of_effects(RUN, &[write()]));

        assert_eq!(report.stderr, ["  x cannot place"]);
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.verdict, ExitStatus::Error);
    }

    #[test]
    fn a_new_file_under_check_is_diffed_against_nothing() {
        let report = of_effects(Run { check: true, ..RUN }, &[write()]);

        assert_eq!(report.stderr, ["--- a.rs", "+++ generated", "@@ -0,0 +1 @@", "+new"]);
        assert_eq!(report.verdict, ExitStatus::Failure);
    }
}
