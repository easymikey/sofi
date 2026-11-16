//! `sofi gen`: write or check the Rust modules of each job, and the editor
//! custom data.

pub(crate) mod config_jobs;
pub(crate) mod job;
pub(crate) mod report;

use std::path::{Path, PathBuf};

use crate::error::{Error as JobError, Nested};
use crate::render::Format;
use job::{Entry, Job, Layout, RenameRule};
use report::{Mode, Report, View};
use sofi_codegen::{Cache, CustomDataData, Effect, Error, Errors};
use sofi_core::config;

use crate::{
    Outcome,
    dependencies::{
        package_field,
        program::{Failure, IoCause},
    },
    render::CoreError,
};

#[derive(Debug, clap::Args)]
pub(crate) struct Gen {
    /// Paths to custom-elements.json files; none generates every `[dependencies]` entry of the config file
    #[arg(requires = "output")]
    manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest
    #[arg(short, long, help_heading = "Output")]
    output: Option<PathBuf>,
    /// What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
    #[arg(long, value_enum, help_heading = "Output")]
    backend: Option<config::Backend>,
    /// How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
    #[arg(long, value_enum, help_heading = "Output")]
    layout: Option<Layout>,
    /// With `--layout features`, print the `[features]` table for Cargo.toml
    #[arg(long, help_heading = "Output")]
    print_features: bool,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, help_heading = "Output")]
    types: Option<PathBuf>,
    /// Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    only: Vec<String>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    except: Vec<String>,
    /// Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). Repeatable, the first rule that matches renames the tag; Rust names keep the original tag
    #[arg(long, value_name = "FROM=TO", help_heading = "Select elements")]
    rename: Vec<RenameRule>,
    /// The config file read when no manifests are given. Each `[dependencies]` entry is keyed by its npm package name and takes the keys `path` (the library folder) or `version` (an npm range, for a registry package), `output` (required), `types`, `backend`, `layout` (as the flags), `only` and `except` (lists of globs) and `rename` (a list of `FROM=TO`)
    #[arg(long, value_name = "PATH", default_value = "sofi.toml", help_heading = "Config")]
    config: PathBuf,
    /// Write nothing; exit 1 with a diff for each output that differs from the generated code
    #[arg(long, help_heading = "Report")]
    check: bool,
    /// How diagnostics and drift are printed on stderr: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text, help_heading = "Report")]
    format: Format,
    /// Print no diagnostics
    #[arg(short, long, help_heading = "Report")]
    quiet: bool,
    /// Also write VS Code `html.customData` JSON for the elements to this file
    #[arg(long, value_name = "PATH", help_heading = "Editor data")]
    vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file
    #[arg(long, value_name = "PATH", help_heading = "Editor data")]
    css_data: Option<PathBuf>,
    /// The package cache to read dependency types from; for tests
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
}

/// What a run of `sofi gen` produced.
pub(crate) struct Run {
    pub(crate) report: Report,
    /// The worst of its jobs.
    pub(crate) outcome: Outcome,
}

/// Every job of the flags or the config file, each planned, written or
/// checked, with what it says.
pub(crate) fn run(args: &Gen) -> Run {
    let view = View {
        mode: args.check.into(),
        format: args.format,
        warnings: args.quiet.into(),
        features: args.print_features.into(),
    };
    match jobs(args) {
        Err(problems) => {
            Run { report: report::rendered(problems, view.format), outcome: Outcome::Failed }
        }
        Ok(jobs) => run_jobs(&jobs, args, view),
    }
}

/// Every job written or checked, then, when all were written, the editor
/// custom data of all of them.
fn run_jobs(jobs: &[Job], args: &Gen, view: View) -> Run {
    let runs: Vec<Run> = jobs.iter().map(|job| run_job(job, view)).collect();
    let outcome = runs.iter().map(|run| run.outcome).max().unwrap_or(Outcome::Clean);
    let editor = if view.mode == Mode::Write && outcome != Outcome::Failed {
        write_editor_data(args, jobs)
    } else {
        Ok(())
    };
    let failure = editor
        .err()
        .map(|errors| report::rendered(errors.into_iter().map(CoreError::from), view.format));
    Run {
        outcome: failure.as_ref().map_or(outcome, |_| Outcome::Failed),
        report: runs.into_iter().map(|run| run.report).chain(failure).collect(),
    }
}

/// Every two entries of `named`, from the config file `config`, where one
/// writes a path the other writes too or one inside it.
pub(crate) fn overlaps(config: &Path, named: &[(String, Job)]) -> Vec<JobError> {
    let outputs: Vec<(&str, PathBuf)> = named
        .iter()
        .flat_map(|(name, job)| {
            job.outputs(module).into_iter().map(move |path| (name.as_str(), path))
        })
        .collect();
    outputs
        .iter()
        .enumerate()
        .flat_map(|(at, later)| overlaps_of(config, later, outputs.iter().take(at)))
        .collect()
}

/// The overlaps of the output `later` with the `earlier` outputs of other
/// entries.
fn overlaps_of<'a>(
    config: &Path,
    (second, path): &(&str, PathBuf),
    earlier: impl Iterator<Item = &'a (&'a str, PathBuf)>,
) -> Vec<JobError> {
    earlier
        .filter(|(first, other)| {
            first != second && (path.starts_with(other) || other.starts_with(path))
        })
        .map(|(first, other)| JobError::Overlap {
            config: config.to_path_buf(),
            first: (*first).to_owned(),
            second: (*second).to_owned(),
            output: if path.starts_with(other) { path.clone() } else { other.clone() },
        })
        .collect()
}

/// The job given by flags, else every entry of the config file.
fn jobs(args: &Gen) -> Result<Vec<Job>, Vec<JobError>> {
    args.output
        .as_ref()
        .filter(|_| !args.manifests.is_empty())
        .map_or_else(|| configured_jobs(args), |output| flag_job(args, output))
        .map(|jobs| {
            jobs.into_iter().map(|job| job.cache(args.cache.clone().map(Cache::new))).collect()
        })
}

/// Every entry of the config file, as jobs; a generation flag, which only
/// the entries set here, is a problem.
fn configured_jobs(args: &Gen) -> Result<Vec<Job>, Vec<JobError>> {
    let flags: Vec<JobError> = [
        ("--output", args.output.is_some()),
        ("--types", args.types.is_some()),
        ("--only", !args.only.is_empty()),
        ("--except", !args.except.is_empty()),
        ("--rename", !args.rename.is_empty()),
        ("--layout", args.layout.is_some()),
        ("--backend", args.backend.is_some()),
    ]
    .into_iter()
    .filter(|(_, given)| *given)
    .map(|(flag, _)| JobError::FlagWithConfig { flag, config: args.config.clone() })
    .collect();
    if !flags.is_empty() {
        return Err(flags);
    }
    std::fs::read_to_string(&args.config)
        .map_err(|error| {
            let cause = IoCause(error.kind());
            vec![JobError::File(Failure::Read { path: args.config.clone(), cause })]
        })
        .and_then(|text| {
            config_jobs::parse_config(
                &args.config,
                &text,
                args.print_features.into(),
                args.cache.clone().map(Cache::new).or_else(Cache::user).as_ref(),
            )
        })
}

/// The one job the flags give, writing to `output`.
fn flag_job(args: &Gen, output: &Path) -> Result<Vec<Job>, Vec<JobError>> {
    let layout = args.layout.unwrap_or(Layout::File);
    if args.print_features && layout != Layout::Features {
        let problem = Nested(Box::new(JobError::PrintFeatures { layout: layout.name() }));
        return Err(vec![JobError::Flags { problem }]);
    }
    Job::try_from(Entry {
        manifests: args.manifests.clone(),
        output: output.to_path_buf(),
        types: args.types.clone(),
        backend: args.backend.unwrap_or(config::Backend::Html),
        layout,
        only: args.only.clone(),
        except: args.except.clone(),
        rename: args.rename.clone(),
        pins: None,
    })
    .map(|job| vec![job])
    .map_err(|problems| {
        problems
            .into_iter()
            .map(|problem| JobError::Flags { problem: Nested(Box::new(problem)) })
            .collect()
    })
}

/// Writes or checks the plan of `job`.
fn run_job(job: &Job, view: View) -> Run {
    let plan = job.plan(module);
    let root = job.target().root();
    let result = plan.check(root).and_then(|effects| {
        match view.mode {
            Mode::Write => apply(&effects),
            Mode::Check => Ok(()),
        }
        .map(|()| effects)
    });
    match result {
        Ok(effects) => Run {
            outcome: if view.mode == Mode::Check && effects.iter().any(Effect::changes_disk) {
                Outcome::Drift
            } else {
                Outcome::Clean
            },
            report: report::effects(&effects, view),
        },
        Err(errors) => Run {
            report: report::rendered(errors.into_iter().map(CoreError::from), view.format),
            outcome: Outcome::Failed,
        },
    }
}

/// Writes the files `effects` say are due and removes the stale ones.
fn apply(effects: &[Effect]) -> Result<(), Errors> {
    effects
        .iter()
        .try_for_each(|effect| match effect {
            Effect::Write { path, new, .. } => write_file(path, new),
            Effect::Remove { path, .. } => std::fs::remove_file(path)
                .map_err(|source| Error::Write { path: path.clone(), source }),
            Effect::Input { .. }
            | Effect::Keep { .. }
            | Effect::Warn { .. }
            | Effect::Features { .. } => Ok(()),
        })
        .map_err(Errors::from)
}

/// Creates the directory of `path` and writes `text` to it.
fn write_file(path: &Path, text: &str) -> Result<(), Error> {
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, text))
        .map_err(|source| Error::Write { path: path.to_path_buf(), source })
}

/// Writes the `--vscode-data` and `--css-data` files that were asked for,
/// each once, from the elements of every manifest of `jobs` under their
/// renamed tags.
fn write_editor_data(flags: &Gen, jobs: &[Job]) -> Result<(), Errors> {
    if flags.vscode_data.is_none() && flags.css_data.is_none() {
        return Ok(());
    }
    let editor: Vec<sofi_codegen::CustomDataElement> = jobs
        .iter()
        .flat_map(|job| {
            job.manifests().iter().map(|manifest| job.editor_elements(manifest).generate())
        })
        .collect::<Result<Vec<_>, Errors>>()?
        .iter()
        .flat_map(|generated| CustomDataData::from(generated).0)
        .collect();
    [(&flags.vscode_data, html_data(&editor)), (&flags.css_data, css_data(&editor))]
        .into_iter()
        .filter_map(|(path, value)| path.as_ref().map(|path| (path, value)))
        .try_for_each(|(path, value)| {
            write_file(path, &format!("{value:#}\n")).map_err(Errors::from)
        })
}

/// VS Code `html.customData`: tags with their attributes and literal values.
fn html_data(elements: &[sofi_codegen::CustomDataElement]) -> serde_json::Value {
    let tags: Vec<serde_json::Value> = elements
        .iter()
        .map(|element| {
            let attributes: Vec<serde_json::Value> =
                element.attributes.iter().map(attribute_data).collect();
            serde_json::json!({
                "name": element.tag,
                "description": element.description.as_deref().unwrap_or_default(),
                "attributes": attributes,
            })
        })
        .collect();
    serde_json::json!({ "version": 1.1, "tags": tags })
}

/// One attribute of `html.customData` with its literal values.
fn attribute_data(attribute: &sofi_codegen::EditorAttribute) -> serde_json::Value {
    let values: Vec<serde_json::Value> =
        attribute.values.iter().map(|value| serde_json::json!({ "name": value })).collect();
    serde_json::json!({
        "name": attribute.name,
        "description": attribute.description.as_deref().unwrap_or_default(),
        "values": values,
    })
}

/// The `::part()` pseudo-elements of `element` for `css.customData`.
fn part_data(
    element: &sofi_codegen::CustomDataElement,
) -> impl Iterator<Item = serde_json::Value> + '_ {
    element.parts.iter().map(move |item| {
        serde_json::json!({
            "name": format!("::part({})", item.name),
            "description": format!("{}: {}", element.tag, item.description),
        })
    })
}

/// VS Code `css.customData`: custom properties and `::part()` pseudo-elements.
fn css_data(elements: &[sofi_codegen::CustomDataElement]) -> serde_json::Value {
    let properties: Vec<serde_json::Value> = elements
        .iter()
        .flat_map(|element| &element.css_properties)
        .map(|item| serde_json::json!({ "name": item.name, "description": item.description }))
        .collect();
    let parts: Vec<serde_json::Value> = elements.iter().flat_map(part_data).collect();
    serde_json::json!({ "version": 1.1, "properties": properties, "pseudoElements": parts })
}

fn manifest_dir(manifest: &Path) -> PathBuf {
    manifest.parent().map_or_else(PathBuf::new, Path::to_path_buf)
}

fn sibling_package_json(manifest: &Path) -> PathBuf {
    manifest_dir(manifest).join("package.json")
}

/// The module name of `manifest`, from the package.json beside it.
fn module(manifest: &Path) -> String {
    module_name(manifest, std::fs::read_to_string(sibling_package_json(manifest)).ok().as_deref())
}

/// The output file stem: package.json `name` without its scope, else the
/// manifest's file stem, as a Rust module name.
fn module_name(manifest: &Path, package_json: Option<&str>) -> String {
    // `Job` refuses a stem that is not UTF-8, so the default is for no stem.
    let name = package_field(package_json, &["name"])
        .and_then(|name| name.rsplit('/').next().map(str::to_owned))
        .or_else(|| manifest.file_stem().and_then(|stem| stem.to_str()).map(str::to_owned))
        .unwrap_or_default();
    rust_name(&name)
}

pub(crate) use sofi_core::config::rust_name;
