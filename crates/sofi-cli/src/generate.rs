//! `sofi gen`: write or check the Rust modules of each job, and the editor
//! custom data.

pub(crate) mod changes;
pub(crate) mod job;
pub(crate) mod report;
pub(crate) mod served;

use std::path::{Path, PathBuf};

use crate::error::{Error as JobError, Nested};
use job::{Entry, Job, Layout};
use report::Report;
use sofi::{__private::CustomDataData, Cache, Error, Errors};
use sofi_core::{codegen, paths};

use sofi_core::{
    exchange::{CodegenChanges, Run as Told},
    report::ExitStatus,
};

use crate::render::CoreError;
use sofi_core::package_json::PackageJson;

use sofi_core::cli::Generate;

/// What a run of `sofi gen` produced.
pub(crate) struct Run {
    pub(crate) report: Report,
    /// The worst of its jobs.
    pub(crate) status: ExitStatus,
}

/// Checked generation inputs. Config entries get their layouts when the plan reads them.
enum Input<'a> {
    Config,
    Explicit(Explicit<'a>),
}

struct Explicit<'a> {
    first: &'a PathBuf,
    rest: &'a [PathBuf],
    output: &'a Path,
    layout: ExplicitLayout,
}

#[derive(Clone, Copy)]
enum ExplicitLayout {
    File,
    Modules,
    Features { print: bool },
}

fn checked_input(args: &Generate) -> Result<Input<'_>, Vec<JobError>> {
    if args.runs_in_core() {
        return Ok(Input::Config);
    }
    let (first, rest) =
        args.manifests.split_first().ok_or_else(|| flags_without_manifests(args))?;
    let output = args.output.as_deref().ok_or_else(|| vec![JobError::MissingOutput])?;
    let layout = match (args.layout.unwrap_or(Layout::File), args.print_features) {
        (Layout::File, false) => ExplicitLayout::File,
        (Layout::Modules, false) => ExplicitLayout::Modules,
        (Layout::Features, print) => ExplicitLayout::Features { print },
        (layout, true) => {
            let problem = Nested(Box::new(JobError::PrintFeatures { layout: layout.name() }));
            return Err(vec![JobError::Flags { problem }]);
        }
    };
    Ok(Input::Explicit(Explicit { first, rest, output, layout }))
}

/// Runs explicit generation. Config generation goes through the core's plan.
pub(crate) fn explicit(args: &Generate) -> Option<Run> {
    let result = match checked_input(args) {
        Ok(Input::Config) => return None,
        Ok(Input::Explicit(input)) => flag_job(&input, args).map(|job| {
            let told = Told {
                check: args.check,
                features: matches!(input.layout, ExplicitLayout::Features { print: true }),
                format: args.format,
            };
            run_explicit(&job, args, told)
        }),
        Err(problems) => Err(problems),
    };
    Some(result.unwrap_or_else(|problems| Run {
        report: report::rendered(problems, args.format),
        status: ExitStatus::Error,
    }))
}

fn run_explicit(job: &Job, args: &Generate, told: Told) -> Run {
    let run = run_job(job, told);
    if told.check || run.status == ExitStatus::Error {
        return run;
    }
    match write_editor_data(args, std::slice::from_ref(job)) {
        Ok(()) => run,
        Err(errors) => Run {
            report: [run.report, report::rendered(errors.iter().map(CoreError), told.format)]
                .into_iter()
                .collect(),
            status: ExitStatus::Error,
        },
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
        .filter(|(first, other)| first != second && paths::overlap(path, other))
        .map(|(first, other)| JobError::Overlap {
            config: config.to_path_buf(),
            first: (*first).to_owned(),
            second: (*second).to_owned(),
            output: if paths::inside(path, other) { path.clone() } else { other.clone() },
        })
        .collect()
}

/// A generation flag, which only the entries of the config file set, is a
/// problem.
fn flags_without_manifests(args: &Generate) -> Vec<JobError> {
    [
        ("--output", args.output.is_some()),
        ("--types", args.types.is_some()),
        ("--only", !args.only.is_empty()),
        ("--except", !args.except.is_empty()),
        ("--rename", !args.rename.is_empty()),
        ("--strip-prefix", args.strip_prefix.is_some()),
        ("--layout", args.layout.is_some()),
        ("--backend", args.backend.is_some()),
        ("--loader", args.loader.is_some()),
    ]
    .into_iter()
    .filter(|(_, given)| *given)
    .map(|(flag, _)| JobError::FlagWithConfig { flag })
    .collect()
}

fn flag_job(input: &Explicit<'_>, args: &Generate) -> Result<Job, Vec<JobError>> {
    let layout = match input.layout {
        ExplicitLayout::File => Layout::File,
        ExplicitLayout::Modules => Layout::Modules,
        ExplicitLayout::Features { .. } => Layout::Features,
    };
    Job::try_from(Entry {
        manifests: std::iter::once(input.first).chain(input.rest).cloned().collect(),
        settings: codegen::CodegenSettings {
            output: input.output.to_path_buf(),
            types: args.types.clone(),
            backend: args.backend.unwrap_or(codegen::Backend::Html),
            loader: args.loader.unwrap_or_default(),
            layout,
            only: args.only.clone(),
            except: args.except.clone(),
            rename: args.rename.clone(),
            strip_prefix: args.strip_prefix.clone(),
        },
        pins: None,
    })
    .map(|job| job.cache(args.cache.clone().map(Cache::new)))
    .map_err(|problems| {
        problems
            .into_iter()
            .map(|problem| JobError::Flags { problem: Nested(Box::new(problem)) })
            .collect()
    })
}

/// Writes or checks the plan of `job`.
fn run_job(job: &Job, told: Told) -> Run {
    let result = changes::of(job)
        .and_then(|changes| applied(&changes, told).map_err(Errors::from).map(|()| changes));
    match result {
        Ok(changes) => {
            let said = told.report(&changes);
            Run { report: Report { stdout: said.lines, stderr: said.stderr }, status: said.status }
        }
        Err(errors) => Run {
            report: report::rendered(errors.iter().map(CoreError), told.format),
            status: ExitStatus::Error,
        },
    }
}

/// Writes `changes`, unless the run only checks.
fn applied(changes: &CodegenChanges, told: Told) -> Result<(), Error> {
    if told.check { Ok(()) } else { changes::apply(changes) }
}

/// Creates the directory of `path` and writes `text` to it, all or nothing.
fn write_file(path: &Path, text: &str) -> Result<(), Error> {
    path.parent()
        .map(std::fs::create_dir_all)
        .unwrap_or(Ok(()))
        .and_then(|()| sofi::__private::replace_file(path, text.as_bytes()))
        .map_err(|source| Error::Write { path: path.to_path_buf(), source })
}

/// Writes the `--vscode-data` and `--css-data` files that were asked for,
/// each once, from the elements of every manifest of `jobs` under their
/// renamed tags.
fn write_editor_data(flags: &Generate, jobs: &[Job]) -> Result<(), Errors> {
    editor_files(flags.vscode_data.as_ref(), flags.css_data.as_ref(), jobs)?
        .iter()
        .try_for_each(|(path, text)| write_file(path, text).map_err(Errors::from))
}

/// The text of the `--vscode-data` and `--css-data` files that were asked for,
/// from the elements of every manifest of `jobs` under their renamed tags.
pub(crate) fn editor_files(
    vscode: Option<&PathBuf>,
    css: Option<&PathBuf>,
    jobs: &[Job],
) -> Result<Vec<(PathBuf, String)>, Errors> {
    if vscode.is_none() && css.is_none() {
        return Ok(Vec::new());
    }
    let editor: Vec<sofi::__private::CustomDataElement> = jobs
        .iter()
        .flat_map(|job| {
            job.manifests().iter().map(|manifest| job.editor_elements(manifest).generate())
        })
        .collect::<Result<Vec<_>, Errors>>()?
        .iter()
        .flat_map(|generated| CustomDataData::from(generated).0)
        .collect();
    Ok([(vscode, html_data(&editor)), (css, css_data(&editor))]
        .into_iter()
        .filter_map(|(path, value)| path.map(|path| (path.clone(), format!("{value:#}\n"))))
        .collect())
}

/// VS Code `html.customData`: tags with their attributes and literal values.
fn html_data(elements: &[sofi::__private::CustomDataElement]) -> serde_json::Value {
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
fn attribute_data(attribute: &sofi::__private::EditorAttribute) -> serde_json::Value {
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
    element: &sofi::__private::CustomDataElement,
) -> impl Iterator<Item = serde_json::Value> + '_ {
    element.parts.iter().map(move |item| {
        serde_json::json!({
            "name": format!("::part({})", item.name),
            "description": format!("{}: {}", element.tag, item.description),
        })
    })
}

/// VS Code `css.customData`: custom properties and `::part()` pseudo-elements.
fn css_data(elements: &[sofi::__private::CustomDataElement]) -> serde_json::Value {
    let properties: Vec<serde_json::Value> = elements
        .iter()
        .flat_map(|element| &element.css_properties)
        .map(|item| serde_json::json!({ "name": item.name, "description": item.description }))
        .collect();
    let parts: Vec<serde_json::Value> = elements.iter().flat_map(part_data).collect();
    serde_json::json!({ "version": 1.1, "properties": properties, "pseudoElements": parts })
}

/// The module name of `manifest`, from the package.json beside it.
pub(crate) fn module(manifest: &Path) -> String {
    module_name(
        manifest,
        std::fs::read_to_string(manifest.with_file_name("package.json")).ok().as_deref(),
    )
}

/// The output file stem: package.json `name` without its scope, else the
/// manifest's file stem, as a Rust module name.
fn module_name(manifest: &Path, package_json: Option<&str>) -> String {
    // `Job` refuses a stem that is not UTF-8, so the default is for no stem.
    let name = package_json
        .and_then(|text| serde_json::from_str::<PackageJson>(text).ok())
        .and_then(|package| package.name)
        .and_then(|name| name.as_str().rsplit('/').next().map(str::to_owned))
        .or_else(|| manifest.file_stem().and_then(|stem| stem.to_str()).map(str::to_owned))
        .unwrap_or_default();
    rust_name(&name)
}

pub(crate) use sofi_core::config::rust_name;

#[cfg(test)]
mod tests {
    use super::module_name;
    use rstest::rstest;
    use std::path::Path;

    #[rstest]
    #[case::scoped(Some(r#"{"name":"@lit/task"}"#), "task")]
    #[case::plain(Some(r#"{"name":"shoelace"}"#), "shoelace")]
    #[case::invalid_name(Some(r#"{"name":"Not A Name"}"#), "custom_elements")]
    #[case::broken(Some("{ broken"), "custom_elements")]
    #[case::absent(None, "custom_elements")]
    fn module_name_of_package(#[case] package_json: Option<&str>, #[case] expected: &str) {
        assert_eq!(module_name(Path::new("custom-elements.json"), package_json), expected);
    }
}
