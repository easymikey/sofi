//! `sofi gen` from the config file: its jobs are planned here, the generator
//! runs in the shell, and the report is made here from what it answers.

mod libraries;
pub(crate) mod work;

use std::path::{Path, PathBuf};

pub(crate) use libraries::Error;
use work::{CodegenChanges, CodegenRequest, CodegenResponse, Editor, Generations};

use crate::{
    codegen::{Backend, Diagnostic, Layout, RenameRule, TagGlob},
    command::Command,
    plan::{Plan, Project, answer::Generated},
    report::{ExitStatus, Format, Report},
};

/// Writes the Rust modules of each job, and the editor custom data.
// `-q` is the global flag of `cli::Cli`: here it would be a second `-q`.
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
    pub only: Vec<TagGlob>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub except: Vec<TagGlob>,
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
    request: CodegenRequest,
    run: Run,
}

impl Generations for Planned {
    fn request(&self) -> CodegenRequest {
        self.request.clone()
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
                request: CodegenRequest { config, jobs, editor, format: run.format },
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
    let (Planned { run, .. }, response) = generated.into_parts();
    match response {
        Err(lines) => failed(lines),
        Ok(CodegenResponse { jobs, editor }) => {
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
                Ok(changes) => of_changes(run, &changes),
                Err(lines) => failed(lines),
            });
            each.chain([editor]).fold(Report::default(), joined)
        }
    }
}

/// A part that failed and said why.
fn failed(lines: Vec<String>) -> Report {
    Report { stderr: lines, status: ExitStatus::Error, ..Report::default() }
}

/// Both reports in one: the second after the first, the status the worse.
fn joined(first: Report, second: Report) -> Report {
    Report {
        files: first.files.into_iter().chain(second.files).collect(),
        removed: [first.removed, second.removed].concat(),
        lines: [first.lines, second.lines].concat(),
        stderr: [first.stderr, second.stderr].concat(),
        warnings: [first.warnings, second.warnings].concat(),
        status: first.status.max(second.status),
    }
}

/// What one job's `changes` write and say: under `--check` nothing is done and
/// the changes are drift.
fn of_changes(run: Run, changes: &CodegenChanges) -> Report {
    let drift = !changes.write.is_empty() || !changes.remove.is_empty();
    Report {
        files: changes
            .write
            .iter()
            .filter(|_| !run.check)
            .map(|(path, (_, new))| (path.clone(), (new.clone().into_bytes(), None)))
            .collect(),
        removed: changes.remove.keys().filter(|_| !run.check).cloned().collect(),
        lines: changes.features_table().filter(|_| run.features).into_iter().collect(),
        stderr: told(run, changes),
        status: if run.check && drift { ExitStatus::Failure } else { ExitStatus::Success },
        ..Report::default()
    }
}

/// The lines of stderr for `changes`: what was skipped unless `-q` hides it,
/// under `--check` the diff of each change, after a write the files kept
/// (unless `-q`).
fn told(run: Run, changes: &CodegenChanges) -> Vec<String> {
    let warned = changes
        .warnings
        .iter()
        .filter(|_| !run.quiet)
        .flat_map(|(manifest, diagnostic)| warned(run.format, manifest, diagnostic));
    let written = changes.write.iter().filter(|_| run.check).flat_map(|(path, (old, new))| {
        changed(run.format, path, old.as_deref().unwrap_or_default(), new)
    });
    let removed =
        changes.remove.iter().filter(|_| run.check).flat_map(|(path, old)| match run.format {
            Format::Json => json(&Line::Remove { path }),
            Format::Text => changed(Format::Text, path, old, ""),
        });
    let kept = changes
        .kept
        .iter()
        .filter(|_| !run.quiet && !run.check)
        .flat_map(|path| kept(run.format, path));
    warned.chain(written).chain(removed).chain(kept).collect()
}

/// The line of what the generator skipped in `manifest`.
fn warned(format: Format, manifest: &Path, diagnostic: &Diagnostic) -> Vec<String> {
    match format {
        Format::Json => json(&Line::Warn { manifest, diagnostic }),
        Format::Text => vec![format!("  ⚠ in {}, {diagnostic}", manifest.display())],
    }
}

/// The line of a file in the output directory that sofi did not write.
fn kept(format: Format, path: &Path) -> Vec<String> {
    match format {
        Format::Json => json(&Line::Keep { path }),
        Format::Text => {
            vec![format!("  ⚠ {} is not generated by sofi so it is kept", path.display())]
        }
    }
}

/// A change as one JSON line.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Line<'a> {
    /// What the generator skipped in a manifest.
    Warn { manifest: &'a Path, diagnostic: &'a Diagnostic },
    /// A file written, or due under `--check`, as a unified diff.
    Write { path: &'a Path, diff: String },
    /// A file removed, or due to be.
    Remove { path: &'a Path },
    /// A file of the output directory that sofi did not write.
    Keep { path: &'a Path },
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
    use rstest::rstest;

    use super::*;

    const RUN: Run = Run { check: false, quiet: false, features: false, format: Format::Text };

    fn written() -> CodegenChanges {
        CodegenChanges {
            write: [("a.rs".into(), (None, "new\n".into()))].into(),
            ..CodegenChanges::default()
        }
    }

    #[rstest]
    #[case::asked(true, &["[features]\n\"a\" = []"])]
    #[case::not_asked(false, &[])]
    fn the_features_table_is_a_line_of_stdout_only_when_asked(
        #[case] features: bool,
        #[case] lines: &[&str],
    ) {
        let changes = CodegenChanges {
            features: [("a".into(), Vec::new())].into(),
            ..CodegenChanges::default()
        };

        assert_eq!(of_changes(Run { features, ..RUN }, &changes).lines, lines);
    }

    #[test]
    fn a_failed_job_does_not_keep_the_others_from_being_written() {
        let report = joined(failed(vec!["  x cannot place".into()]), of_changes(RUN, &written()));

        assert_eq!(report.stderr, ["  x cannot place"]);
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.status, ExitStatus::Error);
    }

    #[test]
    fn a_new_file_under_check_is_diffed_against_nothing() {
        let report = of_changes(Run { check: true, ..RUN }, &written());

        assert_eq!(report.stderr, ["--- a.rs", "+++ generated", "@@ -0,0 +1 @@", "+new"]);
        assert_eq!(report.status, ExitStatus::Failure);
    }
}
