//! `sofi gen` from the config file: its jobs are planned here, the generator
//! runs in the shell, and the report is made here from what it answers.

pub(crate) mod libraries;
pub(crate) mod work;

use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::path::{Path, PathBuf};

pub(crate) use libraries::Error;
use work::{CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs, Generations};

use crate::{
    codegen::{Backend, Diagnostic, Errors, Layout, Loader, RenameRule, TagGlob},
    command::Command,
    plan::{Plan, Project, answer::Generated},
    report::{EffectConflict, ExitStatus, FileChanges, Format, Report},
};

/// Writes the Rust modules of each job, and the custom data files.
#[derive(Debug, Clone, clap::Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap CLI flags map directly to Generate booleans"
)]
pub struct Generate {
    /// One or more custom-elements.json paths. Requires `--output`
    #[arg(long = "manifest", value_name = "PATH", action = clap::ArgAction::Set, num_args = 1.., requires = "output", conflicts_with = "config")]
    pub manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest
    #[arg(short, long, help_heading = "Output")]
    pub output: Option<PathBuf>,
    /// What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `askama` (`askama::FastWritable` / `HtmlSafe`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
    #[arg(long, value_enum, help_heading = "Output")]
    pub backend: Option<Backend>,
    /// How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
    #[arg(long, value_enum, help_heading = "Output")]
    pub layout: Option<Layout>,
    /// How the page loads the library: `import-map` generates import map and module script helpers, `bundle` leaves loading to the library's bundle [default: import-map]
    #[arg(long, value_enum, help_heading = "Output")]
    pub loader: Option<Loader>,
    /// With the features layout, print the `[features]` table for Cargo.toml in text mode or a `features` record with `--format json`
    #[arg(long, help_heading = "Output")]
    pub print_features: bool,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, help_heading = "Output")]
    pub types: Option<PathBuf>,
    /// Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`) on server backends
    #[arg(long, help_heading = "Output")]
    pub meta: bool,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union attribute enums
    #[arg(long, help_heading = "Output")]
    pub serde: bool,
    /// CSS files whose `--*` custom properties become `pub mod tokens` constants
    #[arg(long = "tokens", value_name = "PATH", action = clap::ArgAction::Set, num_args = 1.., help_heading = "Output")]
    pub tokens: Vec<PathBuf>,
    /// Only elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
    #[arg(long, action = clap::ArgAction::Set, num_args = 1.., value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub only: Vec<TagGlob>,
    /// Skip elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
    #[arg(long, action = clap::ArgAction::Set, num_args = 1.., value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub except: Vec<TagGlob>,
    /// Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). The first rule that matches renames the tag; Rust names keep the original tag
    #[arg(long, action = clap::ArgAction::Set, num_args = 1.., value_name = "FROM=TO", help_heading = "Select elements")]
    pub rename: Vec<RenameRule>,
    /// Omit a literal tag prefix from generated Rust names, for example `sl-` for `sl-button`
    #[arg(long, value_name = "PREFIX", help_heading = "Select elements")]
    pub strip_prefix: Option<String>,
    /// Tree-shake generated bindings to components used in project sources
    #[arg(long, help_heading = "Select elements")]
    pub used: bool,
    /// Read manifests from `[dependencies]` entries with an `output`. Use `version` for a registry package or `path` for a local directory. A package used only for vendoring can omit both the manifest and `output`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml", help_heading = "Config")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with a diff for each output that differs from the generated code
    #[arg(long, conflicts_with_all = ["vscode_data", "css_data"], help_heading = "Report")]
    pub check: bool,
    /// How diagnostics and drift are printed: `text` on stderr, or `json` for one object per line on stdout
    #[arg(long, value_enum, default_value_t = Format::Text, help_heading = "Report")]
    pub format: Format,
    /// Also write VS Code `html.customData` JSON for the elements to this file
    #[arg(long, value_name = "PATH", help_heading = "Custom data")]
    pub vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file
    #[arg(long, value_name = "PATH", help_heading = "Custom data")]
    pub css_data: Option<PathBuf>,
    /// The package cache to read dependency types from; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

/// What of the flags the report needs.
///
/// # Examples
///
/// ```
/// use sofi_core::{exchange::{CodegenChanges, RunOptions}, report::Format};
///
/// let run = RunOptions { check: false, features: true, format: Format::Text };
/// let changes = CodegenChanges {
///     features: [("a".to_owned(), Vec::new())].into(),
///     ..CodegenChanges::default()
/// };
/// assert_eq!(run.report(&changes).lines, ["[features]\n\"a\" = []"]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOptions {
    /// `--check`: nothing is written, the changes are drift.
    pub check: bool,
    /// Includes the Cargo features in the selected output format.
    pub features: bool,
    /// How the lines are drawn.
    pub format: Format,
}

/// The jobs, asked of the generator, and how to report what it says.
#[derive(Debug)]
pub(crate) struct GenerationPlan {
    pub(crate) request: CodegenRequest,
    pub(crate) run: RunOptions,
}

impl Generations for GenerationPlan {
    fn request(&self) -> CodegenRequest {
        self.request.clone()
    }
}

impl Command for Generate {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let run =
            RunOptions { check: self.check, features: self.print_features, format: self.format };
        // Under `--check` nothing is written, custom data included.
        let custom_data = CustomDataOutputs {
            html: self.vscode_data.clone().filter(|_| !self.check),
            css: self.css_data.clone().filter(|_| !self.check),
        };
        let config = self.config.clone();
        let used = self.used;
        self.generation_jobs(project) //                  pure and effects: the jobs of the config file
            .map(move |planned| GenerationPlan {
                request: CodegenRequest {
                    config,
                    jobs: planned.jobs,
                    custom_data,
                    format: run.format,
                    used: used || planned.vendor_used,
                    skip_vendor_dir: planned.vendor_dir,
                    scan: planned.vendor_scan,
                    bundle_url: None,
                },
                run,
            }) //                      pure:   the jobs, asked of the generator
            .generate() //             effect: what each job would write
            .map(generation_report) // pure:   Generated<GenerationPlan> -> Report
            .report()
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// The report of what the generator answered.
pub(crate) fn generation_report(generated: Generated<GenerationPlan>) -> Report {
    let (generation, response) = generated.into_parts();
    generation.report(response)
}

impl GenerationPlan {
    pub(super) fn report(self, response: Result<CodegenResponse, Vec<String>>) -> Report {
        match response {
            Err(lines) => Report { stderr: lines, status: ExitStatus::Error, ..Report::default() },
            Ok(response) => self.run.report_response(response),
        }
    }
}

/// A part that failed, for the shell to say why.
fn error_report(errors: Arc<Errors>) -> Report {
    Report { errors: vec![errors], status: ExitStatus::Error, ..Report::default() }
}

/// Report of `--vscode-data` / `--css-data` outputs, each guarded at its own parent directory.
fn custom_data_report(files: Vec<(PathBuf, String)>) -> Report {
    let effects = files.into_iter().fold(FileChanges::new(), |plan, (path, text)| {
        let guard_root = path.parent().map(Path::to_path_buf);
        plan.with_generated_write(path, text.into_bytes(), guard_root)
    });
    Report { effects, ..Report::default() }
}

/// Keep the accumulated buffer while moving the next job's entries into it.
fn joined<T>(mut accumulated: Vec<T>, next: Vec<T>) -> Vec<T> {
    #[expect(clippy::disallowed_methods, reason = "reuse the growing report buffer across jobs")]
    accumulated.extend(next);
    accumulated
}

fn conflict_line(conflict: &EffectConflict, format: Format) -> String {
    match format {
        Format::Text => conflict.to_string(),
        Format::Json => serde_json::json!({
            "kind": "error",
            "severity": "error",
            "message": conflict.to_string(),
            "causes": [],
            "labels": [],
            "related": [],
        })
        .to_string(),
    }
}

/// Both reports in one, accumulating path collisions across all steps.
pub(crate) fn merge_report_pair(
    (first, prior_conflicts): (Report, BTreeSet<PathBuf>),
    second: Report,
    format: Format,
) -> (Report, BTreeSet<PathBuf>) {
    let (effects, conflicts) = first.effects.merge(second.effects);
    let newly_conflicted = conflicts.iter().map(|conflict| conflict.path.clone());
    let all_conflicts: BTreeSet<PathBuf> =
        prior_conflicts.into_iter().chain(newly_conflicted).collect();
    let safe_effects: FileChanges =
        effects.into_ops().into_iter().filter(|(path, _)| !all_conflicts.contains(path)).collect();
    let conflict_lines = conflicts.iter().map(|conflict| conflict_line(conflict, format));
    let conflict_status =
        if conflicts.is_empty() { ExitStatus::Success } else { ExitStatus::Error };
    let report = Report {
        effects: safe_effects,
        lines: joined(first.lines, second.lines),
        stderr: joined(first.stderr, second.stderr).into_iter().chain(conflict_lines).collect(),
        errors: joined(first.errors, second.errors),
        warnings: joined(first.warnings, second.warnings),
        status: first.status.max(second.status).max(conflict_status),
    };
    (report, all_conflicts)
}

/// Both reports in one: the second after the first, the status the worse.
#[cfg(test)]
fn merge_reports(first: Report, second: Report) -> Report {
    merge_report_pair((first, BTreeSet::new()), second, Format::Text).0
}

fn changes_effects(run: RunOptions, changes: &CodegenChanges) -> FileChanges {
    if run.check {
        return FileChanges::new();
    }
    let after_writes = changes.write.iter().fold(FileChanges::new(), |plan, (path, (_, new))| {
        plan.with_generated_write(path.clone(), new.as_bytes().to_vec(), Some(changes.root.clone()))
    });
    changes.remove.keys().fold(after_writes, |plan, path| {
        plan.with_generated_remove(path.clone(), changes.root.clone())
    })
}

impl RunOptions {
    /// What one job's `changes` write and say: under `--check` nothing is done
    /// and the changes are drift.
    pub fn report(self, changes: &CodegenChanges) -> Report {
        let drift = !changes.write.is_empty() || !changes.remove.is_empty();
        let status = match (self.check, drift) {
            (true, true) => ExitStatus::Failure,
            (true, false) | (false, _) => ExitStatus::Success,
        };
        let features = &changes.features;
        let table = match (self.features, self.format) {
            (true, Format::Json) if !features.is_empty() => json(&Line::Features { features }),
            (true, Format::Text) => changes.features_table().into_iter().collect(),
            (false, _) | (true, Format::Json) => Vec::new(),
        };
        let messages = change_lines(self, changes);
        let (lines, stderr) = match self.format {
            Format::Json => (table.into_iter().chain(messages).collect(), Vec::new()),
            Format::Text => (table, messages),
        };
        let effects = changes_effects(self, changes);
        Report { effects, lines, stderr, status, ..Report::default() }
    }

    /// Combines every job and custom data result of a [`CodegenResponse`] into
    /// one [`Report`], preserving disjoint policies and flagging collisions.
    pub fn report_response(self, response: CodegenResponse) -> Report {
        let CodegenResponse { jobs, custom_data_files } = response;
        let custom_data_report = match custom_data_files {
            Ok(files) => custom_data_report(files),
            Err(errors) => error_report(errors),
        };
        let job_reports = jobs.into_iter().map(|job| match job {
            Ok(changes) => self.report(&changes),
            Err(errors) => error_report(errors),
        });
        let format = self.format;
        let init = (Report::default(), BTreeSet::new());
        job_reports
            .chain([custom_data_report])
            .fold(init, |acc, next| merge_report_pair(acc, next, format))
            .0
    }
}

/// The lines about `changes`: what was skipped, the diff of each change under
/// `--check`, the files kept. As JSON every effect is a line, written or due.
/// The caller sends them to stdout as JSON, else to stderr.
fn change_lines(run: RunOptions, changes: &CodegenChanges) -> Vec<String> {
    let as_json = matches!(run.format, Format::Json);
    let diagnostics = changes
        .diagnostics
        .iter()
        .flat_map(|(manifest, diagnostic)| diagnostic_lines(run.format, manifest, diagnostic));
    let writes =
        changes.write.iter().filter(|_| run.check || as_json).flat_map(|(path, (old, new))| {
            diff_lines(run.format, path, old.as_deref().unwrap_or_default(), new)
        });
    let removals =
        changes.remove.iter().filter(|_| run.check || as_json).flat_map(|(path, old)| {
            match run.format {
                Format::Json => json(&Line::Remove { path }),
                Format::Text => diff_lines(Format::Text, path, old, ""),
            }
        });
    let retained_files = changes
        .keep
        .iter()
        .filter(|_| as_json || !run.check)
        .flat_map(|path| kept_file_lines(run.format, path));
    diagnostics.chain(writes).chain(removals).chain(retained_files).collect()
}

/// The line of what the generator skipped in `manifest`.
fn diagnostic_lines(format: Format, manifest: &Path, diagnostic: &Diagnostic) -> Vec<String> {
    match format {
        Format::Json => json(&Line::Warn { manifest, diagnostic }),
        Format::Text => vec![format!("  ⚠ in {}, {diagnostic}", manifest.display())],
    }
}

/// The line of a file in the output directory that sofi did not write.
fn kept_file_lines(format: Format, path: &Path) -> Vec<String> {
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
    /// Cargo feature names and their dependencies.
    Features { features: &'a BTreeMap<String, Vec<String>> },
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
    // A non-UTF-8 path cannot be serialized. Omit that record rather than panicking in json!.
    match serde_json::to_string(line) {
        Ok(text) => vec![text],
        Err(_) => Vec::new(),
    }
}

/// The change of `path` from `old` to `new`: the first 40 diff lines as
/// text, the whole diff as one JSON line.
fn diff_lines(format: Format, path: &Path, old: &str, new: &str) -> Vec<String> {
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

    const RUN: RunOptions = RunOptions { check: false, features: false, format: Format::Text };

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

        assert_eq!(RunOptions { features, ..RUN }.report(&changes).lines, lines);
    }

    #[test]
    fn a_failed_job_does_not_keep_the_others_from_being_written() {
        let report = merge_reports(
            error_report(Arc::new(Errors::from(crate::codegen::Error::OutDir))),
            RUN.report(&written()),
        );

        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.effects.len(), 1);
        assert_eq!(report.status, ExitStatus::Error);
    }

    #[test]
    fn root_empty_output_and_parent_custom_data_keep_independent_guard_roots() {
        use crate::report::{FileOp, FileRole, WritePolicy};

        let response = CodegenResponse {
            jobs: vec![Ok(CodegenChanges {
                root: PathBuf::new(),
                write: [("ui.rs".into(), (None, "pub fn ui() {}\n".into()))].into(),
                ..CodegenChanges::default()
            })],
            custom_data_files: Ok(vec![("../editor.json".into(), "{}\n".into())]),
        };
        let report = RUN.report_response(response);

        assert_eq!(report.status, ExitStatus::Success);
        assert_eq!(
            report.effects.get(Path::new("ui.rs")),
            Some(&FileOp::Write {
                bytes: b"pub fn ui() {}\n".to_vec(),
                policy: WritePolicy::generated(Some(PathBuf::new()), None, FileRole::Ordinary),
            })
        );
        assert_eq!(
            report.effects.get(Path::new("../editor.json")),
            Some(&FileOp::Write {
                bytes: b"{}\n".to_vec(),
                policy: WritePolicy::generated(Some("..".into()), None, FileRole::Ordinary),
            })
        );
    }

    #[test]
    fn merge_reports_preserves_guarded_project_and_rejects_path_collisions() {
        use crate::report::{Expected, FileOp, WritePolicy};

        let project_report = Report::config_edit("sofi.toml".into(), "[pins]\n".into());
        let first_gen = RUN.report(&CodegenChanges {
            root: "out".into(),
            write: [
                ("out/a.rs".into(), (None, "first\n".into())),
                ("out/keep.rs".into(), (None, "keep\n".into())),
            ]
            .into(),
            ..CodegenChanges::default()
        });
        let colliding_gen = RUN.report(&CodegenChanges {
            root: "out".into(),
            write: [("out/a.rs".into(), (None, "second\n".into()))].into(),
            ..CodegenChanges::default()
        });

        let merged = [project_report, first_gen, colliding_gen]
            .into_iter()
            .fold(Report::default(), merge_reports);

        assert_eq!(merged.status, ExitStatus::Error);
        assert_eq!(merged.stderr, ["conflicting file effect at out/a.rs"]);
        assert_eq!(
            merged.effects.get(Path::new("sofi.toml")),
            Some(&FileOp::Write {
                bytes: b"[pins]\n".to_vec(),
                policy: WritePolicy::guarded_project(Expected::OriginalRead, 0),
            })
        );
        assert_eq!(merged.effects.written_bytes(Path::new("out/keep.rs")), Some(&b"keep\n"[..]));
        assert_eq!(merged.effects.get(Path::new("out/a.rs")), None);
    }

    #[test]
    fn a_new_file_under_check_is_diffed_against_nothing() {
        let report = RunOptions { check: true, ..RUN }.report(&written());

        assert_eq!(report.stderr, ["--- a.rs", "+++ generated", "@@ -0,0 +1 @@", "+new"]);
        assert_eq!(report.status, ExitStatus::Failure);
    }

    fn replaced() -> CodegenChanges {
        CodegenChanges {
            write: [("out/a.rs".into(), (Some("old\n".into()), "new\n".into()))].into(),
            ..CodegenChanges::default()
        }
    }

    fn stale() -> CodegenChanges {
        CodegenChanges {
            remove: [("out/b.rs".into(), "old\n".into())].into(),
            ..CodegenChanges::default()
        }
    }

    fn foreign() -> CodegenChanges {
        CodegenChanges { keep: ["out/keep.rs".into()].into(), ..CodegenChanges::default() }
    }

    #[rstest]
    #[case::json_write_due(
        replaced(),
        true,
        &[r#"{"kind":"write","path":"out/a.rs","diff":"--- out/a.rs\n+++ generated\n@@ -1 +1 @@\n-old\n+new\n"}"#]
    )]
    #[case::json_write_done(
        replaced(),
        false,
        &[r#"{"kind":"write","path":"out/a.rs","diff":"--- out/a.rs\n+++ generated\n@@ -1 +1 @@\n-old\n+new\n"}"#]
    )]
    #[case::json_remove_due(stale(), true, &[r#"{"kind":"remove","path":"out/b.rs"}"#])]
    #[case::json_remove_done(stale(), false, &[r#"{"kind":"remove","path":"out/b.rs"}"#])]
    #[case::json_keep(foreign(), false, &[r#"{"kind":"keep","path":"out/keep.rs"}"#])]
    #[case::json_keep_under_check(foreign(), true, &[r#"{"kind":"keep","path":"out/keep.rs"}"#])]
    fn json_lines_are_on_stdout_and_stderr_has_none(
        #[case] changes: CodegenChanges,
        #[case] check: bool,
        #[case] lines: &[&str],
    ) {
        let report = RunOptions { check, format: Format::Json, ..RUN }.report(&changes);

        assert_eq!(
            (report.lines, report.stderr),
            (lines.iter().map(ToString::to_string).collect(), Vec::new())
        );
    }

    #[cfg(unix)]
    #[test]
    fn json_omits_only_the_file_with_a_non_utf8_path() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let changes = CodegenChanges {
            keep: [PathBuf::from(OsStr::from_bytes(b"\xff")), "ok.rs".into()].into(),
            ..CodegenChanges::default()
        };
        let report = RunOptions { format: Format::Json, ..RUN }.report(&changes);
        assert_eq!(report.lines, [r#"{"kind":"keep","path":"ok.rs"}"#]);
    }

    #[rstest]
    #[case::a_kept_file_is_a_warning(
        foreign(),
        false,
        Format::Text,
        &["  ⚠ out/keep.rs is not generated by sofi so it is kept"]
    )]
    #[case::a_kept_file_is_not_drift(foreign(), true, Format::Text, &[])]
    #[case::a_write_says_nothing(replaced(), false, Format::Text, &[])]
    fn text_lines_are_on_stderr(
        #[case] changes: CodegenChanges,
        #[case] check: bool,
        #[case] format: Format,
        #[case] lines: &[&str],
    ) {
        assert_eq!(RunOptions { check, format, ..RUN }.report(&changes).stderr, lines);
    }
}
