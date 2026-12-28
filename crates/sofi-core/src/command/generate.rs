//! `sofi gen` from the config file: its jobs are planned here, the generator
//! runs in the shell, and the report is made here from what it answers.

pub(crate) mod libraries;
pub(crate) mod work;

use alloc::{
    borrow::Cow,
    collections::{BTreeMap, btree_map::Entry},
    sync::Arc,
};
use std::path::{Path, PathBuf};

use sofi_types::{
    codegen::{Backend, Diagnostic, Errors, Layout, Loader, RenameRule, TagGlob},
    import_base::ImportBase,
    package_name::{PackageId, PackageName},
    pin::Pins,
};

use crate::{
    command::{
        Command,
        generate::libraries::{GenerationProject, PlannedJobs},
        generate::work::{
            AssetSource, CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs,
            Stylesheets,
        },
    },
    config::VendorConfig,
    diagnostics,
    plan::{Plan, Project, answer::Generated},
    report::{ExitStatus, FileChangeConflict, FileChanges, FileOp, Format, Report, WritePolicy},
};

/// Writes the Rust modules of each job, and the custom data files.
///
/// [`crate::execute`] accepts only [config jobs](Self::uses_config_jobs). The
/// CLI handles explicit manifests separately; passing them to the planner
/// returns an error before any requests are made.
///
/// # Examples
/// ```
/// use sofi_core::{cli::Generate, event::Verbosity, Responses, Round, execute};
/// let explicit = Generate { manifests: vec!["cem.json".into()], ..Generate::default() };
/// let round = execute(explicit, &Responses::default(), Verbosity::Normal);
/// assert!(matches!(round, Round::Done { result: Err(_), .. }));
/// ```
#[derive(Debug, Clone)]
pub struct Generate {
    /// One or more custom-elements.json paths. Requires `--output`
    pub manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest
    pub output: Option<PathBuf>,
    /// What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
    pub backend: Option<Backend>,
    /// How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
    pub layout: Option<Layout>,
    /// How the page loads the library: `import-map` generates import map and module script helpers, `bundle` leaves loading to the library's bundle [default: import-map]
    pub loader: Option<Loader>,
    /// With the features layout, print the `[features]` table for Cargo.toml in text mode or a `features` record with `--format json`
    pub print_features: bool,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    pub types: Option<PathBuf>,
    /// Optional metadata and serialization in generated bindings.
    pub bindings: BindingOptions,
    /// CSS files whose `--*` custom properties become `pub mod tokens` constants
    pub tokens: Vec<PathBuf>,
    /// Only elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
    pub only: Vec<TagGlob>,
    /// Skip elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
    pub except: Vec<TagGlob>,
    /// Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). The first rule that matches renames the tag; Rust names keep the original tag
    pub rename: Vec<RenameRule>,
    /// Omit a literal tag prefix from generated Rust names, for example `sl-` for `sl-button`
    pub strip_prefix: Option<String>,
    /// Tree-shake generated bindings to components used in project sources
    pub used: bool,
    /// Read manifests from `[dependencies]` entries with an `output`. Use `version` for a registry package or `path` for a local directory. A package used only for vendoring can omit both the manifest and `output`
    pub config: PathBuf,
    /// Write nothing; exit 1 with a diff for each output that differs from the generated code
    pub check: bool,
    /// How diagnostics and drift are printed: `text` on stderr, or `json` for one object per line on stdout
    pub format: Format,
    /// Also write VS Code `html.customData` JSON for the elements to this file
    pub vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file
    pub css_data: Option<PathBuf>,
    /// The package cache to read dependency types from; for tests
    pub cache: Option<PathBuf>,
}

/// Optional metadata and serialization in generated bindings.
#[derive(Debug, Clone, Copy, Default)]
pub struct BindingOptions {
    /// Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`)
    pub meta: bool,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union attribute enums
    pub serde: bool,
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

impl Default for Generate {
    fn default() -> Self {
        Self {
            manifests: Vec::new(),
            output: None,
            backend: None,
            layout: None,
            loader: None,
            print_features: false,
            types: None,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            strip_prefix: None,
            config: "sofi.toml".into(),
            check: false,
            format: Format::Text,
            vscode_data: None,
            css_data: None,
            cache: None,
            bindings: BindingOptions::default(),
            tokens: Vec::new(),
            used: false,
        }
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
        let used = self.used;
        let mode = GenerationMode::Generate { format: run.format, custom_data };
        self.generation_jobs(project)
            .map(move |planned| (planned.into_request(used, mode), run))
            .generate()
            .map(generation_report)
            .report()
    }

    fn format(&self) -> Format {
        self.format
    }
}

pub(in crate::command) enum GenerationMode<'a> {
    Generate { format: Format, custom_data: CustomDataOutputs },
    Sync(Option<&'a crate::exchange::VendorOutcome>),
}

fn asset_source(
    name: &PackageName,
    libraries: &mut BTreeMap<PackageName, PathBuf>,
    pins: &Pins,
) -> Option<AssetSource> {
    if let Some(dir) = libraries.remove(name) {
        return Some(AssetSource::Directory(dir));
    }
    let pin = pins.get(name)?;
    Some(AssetSource::Registry(PackageId::from((name, pin)), pin.integrity.clone()))
}

fn configured_stylesheets(project: &mut GenerationProject) -> Stylesheets {
    let packages = project
        .asset_order
        .iter()
        .filter_map(|name| {
            let paths = project.assets.remove(name)?;
            let source = asset_source(name, &mut project.libraries, &project.config.pins)?;
            Some((source, paths))
        })
        .collect();
    Stylesheets::Configured { url_prefix: url_prefix(project.vendor.as_ref()), packages }
}

pub(in crate::command) fn url_prefix(vendor: Option<&VendorConfig>) -> String {
    vendor
        .and_then(|v| v.url_prefix.as_ref())
        .map(ImportBase::as_str)
        .unwrap_or("/vendor")
        .to_owned()
}

impl PlannedJobs {
    pub(in crate::command) fn into_request(
        mut self,
        used: bool,
        mode: GenerationMode<'_>,
    ) -> CodegenRequest {
        let (format, custom_data, outcome) = match mode {
            GenerationMode::Generate { format, custom_data } => (format, custom_data, None),
            GenerationMode::Sync(outcome) => (Format::Text, CustomDataOutputs::default(), outcome),
        };
        let stylesheets = match outcome {
            Some(outcome) => Stylesheets::Resolved(outcome.stylesheet_urls.clone()),
            None => configured_stylesheets(&mut self.project),
        };
        let project = self.project;
        let vendor = project.vendor;
        CodegenRequest {
            config: project.config.path,
            jobs: self.jobs,
            custom_data,
            format,
            used: used || vendor.as_ref().is_some_and(|v| v.used),
            skip_vendor_dir: vendor.as_ref().map(|v| project.config.dir.join(&v.dir)),
            scan: vendor.map(|v| v.scan).unwrap_or_default(),
            data_attributes: project.data_attributes,
            bundle_url: outcome.and_then(|outcome| outcome.bundle_url.clone()),
            stylesheets,
        }
    }
}

fn generation_report(generated: Generated<RunOptions>) -> Report {
    let (run, response) = generated.into_parts();
    run.report_result(response)
}

/// A part that failed, for the shell to say why.
fn error_report(errors: Arc<Errors>) -> Report {
    Report { errors: vec![errors], status: ExitStatus::Error, ..Report::default() }
}

/// Report of `--vscode-data` / `--css-data` outputs, each guarded at its own parent directory.
fn custom_data_report(files: Vec<(PathBuf, String)>) -> Report {
    let changes = files.into_iter().fold(FileChanges::new(), |plan, (path, text)| {
        let guard_root = path.parent().map(Path::to_path_buf);
        plan.with_generated_write(path, text.into_bytes(), guard_root)
    });
    Report { changes, ..Report::default() }
}

fn conflict_line(conflict: &FileChangeConflict, format: Format) -> String {
    let code = "SOFI0520";
    let help = diagnostics::help(code);
    match format {
        Format::Text => format!("{conflict}  {help} (sofi explain {code})"),
        Format::Json => serde_json::json!({
            "kind": "error",
            "severity": "error",
            "message": conflict.to_string(),
            "code": code,
            "help": help,
            "causes": [],
            "labels": [],
            "related": [],
        })
        .to_string(),
    }
}

fn record_change(
    paths: &mut BTreeMap<PathBuf, Option<FileOp>>,
    (path, op): (PathBuf, FileOp),
) -> Option<FileChangeConflict> {
    match paths.entry(path) {
        Entry::Vacant(slot) => {
            slot.insert(Some(op));
            None
        }
        Entry::Occupied(mut slot) => {
            slot.get_mut().take_if(|existing| *existing != op)?;
            Some(FileChangeConflict { path: slot.key().clone() })
        }
    }
}

fn record_job(
    paths: &mut BTreeMap<PathBuf, Option<FileOp>>,
    mut report: Report,
    format: Format,
) -> Report {
    let messages = core::mem::take(&mut report.changes)
        .into_iter()
        .filter_map(|entry| record_change(paths, entry))
        .map(|conflict| {
            report.status = ExitStatus::Error;
            conflict_line(&conflict, format)
        });
    report.stderr = report.stderr.into_iter().chain(messages).collect();
    report
}

/// Merge jobs in order. A conflict permanently excludes its path, even if a
/// later job agrees with an earlier one. Emit it once at the conflicting job.
pub(in crate::command) fn combine_reports(
    reports: impl IntoIterator<Item = Report>,
    format: Format,
) -> Report {
    let mut paths = BTreeMap::new();
    let mut jobs: Vec<_> =
        reports.into_iter().map(|report| record_job(&mut paths, report, format)).collect();
    Report {
        changes: paths.into_iter().filter_map(|(path, op)| Some((path, op?))).collect(),
        status: jobs.iter().map(|job| job.status).max().unwrap_or_default(),
        lines: jobs.iter_mut().flat_map(|job| core::mem::take(&mut job.lines)).collect(),
        stderr: jobs.iter_mut().flat_map(|job| core::mem::take(&mut job.stderr)).collect(),
        errors: jobs.iter_mut().flat_map(|job| core::mem::take(&mut job.errors)).collect(),
        warnings: jobs.into_iter().flat_map(|job| job.warnings).collect(),
    }
}

fn file_changes(run: RunOptions, changes: Cow<'_, CodegenChanges>) -> FileChanges {
    if run.check {
        return FileChanges::new();
    }
    let CodegenChanges { root, write, remove, .. } = changes.into_owned();
    let writes = write.into_iter().map(|(path, (original, new))| {
        let policy = WritePolicy::Reconciled { guard_root: root.clone(), original };
        (path, FileOp::Write { bytes: new.into_bytes(), policy })
    });
    let removals = remove.into_iter().map(|(path, old)| {
        (path, FileOp::Remove { guard_root: root.clone(), original: Some(old) })
    });
    writes.chain(removals).collect()
}

impl RunOptions {
    pub(in crate::command) fn report_result(
        self,
        response: Result<CodegenResponse, Vec<String>>,
    ) -> Report {
        match response {
            Err(lines) => Report { stderr: lines, status: ExitStatus::Error, ..Report::default() },
            Ok(response) => self.report_response(response),
        }
    }

    /// What one job's `changes` write and say: under `--check` nothing is done
    /// and the changes are drift.
    pub fn report(self, changes: &CodegenChanges) -> Report {
        self.job_report(Cow::Borrowed(changes))
    }

    fn job_report(self, changes: Cow<'_, CodegenChanges>) -> Report {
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
        let messages = change_lines(self, &changes);
        let (lines, stderr) = match self.format {
            Format::Json => (table.into_iter().chain(messages).collect(), Vec::new()),
            Format::Text => (table, messages),
        };
        Report { changes: file_changes(self, changes), lines, stderr, status, ..Report::default() }
    }

    /// Combines every job and custom data result of a [`CodegenResponse`] into
    /// one [`Report`], preserving disjoint policies and flagging collisions.
    /// Check mode never schedules writes, even if the shell returns unsolicited
    /// editor files. These carry full contents, not a drift comparison.
    pub fn report_response(self, response: CodegenResponse) -> Report {
        let CodegenResponse { jobs, custom_data_files, diagnostics } = response;
        let custom_data_report = match custom_data_files {
            Ok(_) if self.check => Report::default(),
            Ok(files) => custom_data_report(files),
            Err(errors) => error_report(errors),
        };
        let config_diagnostics = config_diagnostics_report(self.format, &diagnostics);
        let job_reports = jobs.into_iter().map(|job| match job {
            Ok(changes) => self.job_report(Cow::Owned(changes)),
            Err(errors) => error_report(errors),
        });
        combine_reports(
            [config_diagnostics].into_iter().chain(job_reports).chain([custom_data_report]),
            self.format,
        )
    }
}

fn config_diagnostics_report(format: Format, diagnostics: &[(PathBuf, Diagnostic)]) -> Report {
    let messages: Vec<String> = diagnostics
        .iter()
        .flat_map(|(path, diagnostic)| diagnostic_lines(format, path, diagnostic))
        .collect();
    let (lines, stderr) = match format {
        Format::Json => (messages, Vec::new()),
        Format::Text => (Vec::new(), messages),
    };
    Report { lines, stderr, status: ExitStatus::Success, ..Report::default() }
}

/// The lines about `changes`: what was skipped, the diff of each change under
/// `--check`, the files kept. As JSON every file change is a line, written or due.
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
    let code = diagnostic.diagnostic_code();
    let help = diagnostics::help(code);
    match format {
        Format::Json => json(&Line::Warn { manifest, diagnostic, code, help }),
        // This diagnostic's public message already tells the user to run sofi fetch.
        Format::Text if matches!(diagnostic, Diagnostic::MissingDependency { .. }) => {
            vec![format!("  ⚠ in {}, {diagnostic} (sofi explain {code})", manifest.display())]
        }
        Format::Text => vec![format!(
            "  ⚠ in {}, {diagnostic}  {help} (sofi explain {code})",
            manifest.display()
        )],
    }
}

/// The line of a file in the output directory that sofi did not write.
fn kept_file_lines(format: Format, path: &Path) -> Vec<String> {
    let code = "SOFI0614";
    let help = diagnostics::help(code);
    match format {
        Format::Json => json(&Line::Keep { path, code, help }),
        Format::Text => {
            vec![format!(
                "  ⚠ {} is not generated by sofi so it is kept  {help} (sofi explain {code})",
                path.display()
            )]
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
    Warn { manifest: &'a Path, diagnostic: &'a Diagnostic, code: &'static str, help: &'static str },
    /// A file written, or due under `--check`, as a unified diff.
    Write { path: &'a Path, diff: String },
    /// A file removed, or due to be.
    Remove { path: &'a Path },
    /// A file of the output directory that sofi did not write.
    Keep { path: &'a Path, code: &'static str, help: &'static str },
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
    use alloc::sync::Arc;
    use std::path::{Path, PathBuf};
    #[cfg(unix)]
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    use rstest::rstest;
    use sofi_types::codegen::{self, Diagnostic, Errors};

    use crate::{
        command::generate::{
            RunOptions, combine_reports, error_report,
            work::{CodegenChanges, CodegenResponse},
        },
        diagnostics,
        report::{ExitStatus, Expected, FileOp, FileRole, Format, Report, WritePolicy},
    };

    const RUN: RunOptions = RunOptions { check: false, features: false, format: Format::Text };

    #[test]
    fn warnings_preserve_suggestions_and_nested_diagnostic_without_failing() {
        let diagnostic = Diagnostic::UnusedGlob {
            glob: "sl-buton".into(),
            closest: Some("sl-button".parse().unwrap()),
        };
        let changes = CodegenChanges {
            diagnostics: vec![("ui/elements.json".into(), diagnostic.clone())],
            ..CodegenChanges::default()
        };
        let report = RUN.report(&changes);
        assert_eq!(report.status, ExitStatus::Success);
        assert!(report.stderr[0].contains("ui/elements.json"));
        assert!(report.stderr[0].contains("did you mean \"sl-button\"?"));
        assert!(report.stderr[0].contains("sofi explain SOFI0613"));
        let json = RunOptions { format: Format::Json, check: true, ..RUN }.report(&changes);
        assert_eq!(json.status, ExitStatus::Success);
        assert_eq!(json.stderr, [""; 0]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json.lines[0]).unwrap(),
            serde_json::json!({
                "kind": "warn",
                "manifest": "ui/elements.json",
                "diagnostic": diagnostic,
                "code": "SOFI0613",
                "help": diagnostics::lookup("SOFI0613").unwrap().help,
            })
        );
    }

    #[test]
    fn a_missing_dependency_suggests_fetch_once() {
        let changes = CodegenChanges {
            diagnostics: vec![(
                "ui/cem.json".into(),
                Diagnostic::MissingDependency { name: "kit".into(), version: "1.0.0".into() },
            )],
            ..CodegenChanges::default()
        };
        let report = RUN.report(&changes);
        assert_eq!(report.stderr[0].matches("sofi fetch").count(), 1);
        assert!(report.stderr[0].contains("sofi explain SOFI0610"));
    }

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
        let report = combine_reports(
            [error_report(Arc::new(Errors::from(codegen::Error::OutDir))), RUN.report(&written())],
            Format::Text,
        );

        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.changes.len(), 1);
        assert_eq!(report.status, ExitStatus::Error);
    }

    #[test]
    fn check_never_commits_custom_data_returned_by_the_shell() {
        let response = CodegenResponse {
            jobs: vec![Ok(written())],
            custom_data_files: Ok(vec![("editor.json".into(), "{}\n".into())]),
            diagnostics: Vec::new(),
        };
        let report = RunOptions { check: true, ..RUN }.report_response(response);
        assert_eq!(report.status, ExitStatus::Failure);
        assert!(report.changes.is_empty());
    }

    #[test]
    fn root_empty_output_and_parent_custom_data_keep_independent_guard_roots() {
        let response = CodegenResponse {
            jobs: vec![Ok(CodegenChanges {
                root: PathBuf::new(),
                write: [("ui.rs".into(), (None, "pub fn ui() {}\n".into()))].into(),
                ..CodegenChanges::default()
            })],
            custom_data_files: Ok(vec![("../editor.json".into(), "{}\n".into())]),
            diagnostics: Vec::new(),
        };
        let report = RUN.report_response(response);

        assert_eq!(report.status, ExitStatus::Success);
        assert_eq!(
            report.changes.get(Path::new("ui.rs")),
            Some(&FileOp::Write {
                bytes: b"pub fn ui() {}\n".to_vec(),
                policy: WritePolicy::Reconciled { guard_root: PathBuf::new(), original: None },
            })
        );
        assert_eq!(
            report.changes.get(Path::new("../editor.json")),
            Some(&FileOp::Write {
                bytes: b"{}\n".to_vec(),
                policy: WritePolicy::generated(Some("..".into()), None, FileRole::Ordinary),
            })
        );
    }

    #[test]
    fn conflicting_outputs_have_an_actionable_json_error() {
        let reports =
            ["first", "second"].map(|text| Report::config_edit("sofi.toml".into(), text.into()));
        let merged = combine_reports(reports, Format::Json);
        assert_eq!(merged.status, ExitStatus::Error);
        let json: serde_json::Value = serde_json::from_str(&merged.stderr.join("\n")).unwrap();
        assert_eq!(json["code"], "SOFI0520");
        assert_eq!(json["help"], diagnostics::help("SOFI0520"));
        assert_eq!(json["message"], "conflicting file change at sofi.toml");
    }

    #[test]
    fn merge_reports_preserves_guarded_project_and_rejects_path_collisions() {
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

        let merged = combine_reports(
            [
                project_report,
                first_gen,
                colliding_gen,
                RUN.report(&CodegenChanges {
                    root: "out".into(),
                    write: [("out/a.rs".into(), (None, "first\n".into()))].into(),
                    ..CodegenChanges::default()
                }),
            ],
            Format::Text,
        );

        assert_eq!(merged.status, ExitStatus::Error);
        assert_eq!(
            merged.stderr,
            [format!(
                "conflicting file change at out/a.rs  {} (sofi explain SOFI0520)",
                diagnostics::help("SOFI0520")
            )]
        );
        assert_eq!(
            merged.changes.get(Path::new("sofi.toml")),
            Some(&FileOp::Write {
                bytes: b"[pins]\n".to_vec(),
                policy: WritePolicy::guarded_project(Expected::OriginalRead, 0),
            })
        );
        assert_eq!(merged.changes.written_bytes(Path::new("out/keep.rs")), Some(&b"keep\n"[..]));
        assert_eq!(merged.changes.get(Path::new("out/a.rs")), None);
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
    #[case::json_keep(foreign(), false, &[r#"{"kind":"keep","path":"out/keep.rs","code":"SOFI0614","help":"Keep handwritten files outside the generated module directory."}"#])]
    #[case::json_keep_under_check(foreign(), true, &[r#"{"kind":"keep","path":"out/keep.rs","code":"SOFI0614","help":"Keep handwritten files outside the generated module directory."}"#])]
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
        let changes = CodegenChanges {
            keep: [PathBuf::from(OsStr::from_bytes(b"\xff")), "ok.rs".into()].into(),
            ..CodegenChanges::default()
        };
        let report = RunOptions { format: Format::Json, ..RUN }.report(&changes);
        assert_eq!(
            report.lines,
            [
                r#"{"kind":"keep","path":"ok.rs","code":"SOFI0614","help":"Keep handwritten files outside the generated module directory."}"#
            ]
        );
    }

    #[rstest]
    #[case::a_kept_file_is_a_warning(
        foreign(),
        false,
        Format::Text,
        &["  ⚠ out/keep.rs is not generated by sofi so it is kept  Keep handwritten files outside the generated module directory. (sofi explain SOFI0614)"]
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
