//! `sofi gen`: write or check the Rust modules of each job, and the editor
//! custom data.

pub(crate) mod changes;
pub(crate) mod configured;
pub(crate) mod job;
pub(crate) mod report;

use std::path::{Component, Path, PathBuf};

use crate::error::{Error as JobError, Nested};
use job::{Job, JobInputs, Layout};
use report::Report;
use sofi::{__private::CustomDataElements, Cache, Error, Errors};
use sofi_core::{codegen, paths};

use sofi_core::{
    exchange::{CodegenChanges, RunOptions},
    report::ExitStatus,
};

use crate::render::GenerationError;
use sofi_core::package_json::PackageJson;

use sofi_core::cli::Generate;

/// What a run of `sofi gen` produced.
pub(crate) struct GenerationOutcome {
    pub(crate) report: Report,
    /// The worst of its jobs.
    pub(crate) status: ExitStatus,
}

/// Checked generation inputs. Config entries get their layouts when the plan reads them.
enum Input<'a> {
    Config,
    Manifests(ManifestFlags<'a>),
}

struct ManifestFlags<'a> {
    first: &'a PathBuf,
    rest: &'a [PathBuf],
    output: &'a Path,
    layout: FlagLayout,
}

#[derive(Clone, Copy)]
enum FlagLayout {
    File,
    Modules,
    Features { print: bool },
}

fn checked_input(args: &Generate) -> Result<Input<'_>, Vec<JobError>> {
    if args.uses_config_jobs() {
        return Ok(Input::Config);
    }
    let (first, rest) =
        args.manifests.split_first().ok_or_else(|| flags_without_manifests(args))?;
    let output = args.output.as_deref().ok_or_else(|| vec![JobError::MissingOutput])?;
    let layout = match (args.layout.unwrap_or(Layout::File), args.print_features) {
        (Layout::File, false) => FlagLayout::File,
        (Layout::Modules, false) => FlagLayout::Modules,
        (Layout::Features, print) => FlagLayout::Features { print },
        (layout, true) => {
            let problem = Nested(Box::new(JobError::PrintFeatures { layout: layout.name() }));
            return Err(vec![JobError::Flags { problem }]);
        }
    };
    Ok(Input::Manifests(ManifestFlags { first, rest, output, layout }))
}

/// Runs explicit generation. Config generation goes through the core's plan.
pub(crate) fn generate_from_flags(args: &Generate) -> Option<GenerationOutcome> {
    let result = match checked_input(args) {
        Ok(Input::Config) => return None,
        Ok(Input::Manifests(input)) => flag_job(&input, args).map(|job| {
            let options = RunOptions {
                check: args.check,
                features: matches!(input.layout, FlagLayout::Features { print: true }),
                format: args.format,
            };
            run_explicit(&job, args, options)
        }),
        Err(problems) => Err(problems),
    };
    Some(result.unwrap_or_else(|problems| GenerationOutcome {
        report: report::render_errors(problems, args.format),
        status: ExitStatus::Error,
    }))
}

fn run_explicit(job: &Job, args: &Generate, options: RunOptions) -> GenerationOutcome {
    if let Err(problems) = check_custom_data_outputs(
        std::iter::once(("--output", job)),
        args.vscode_data.as_deref(),
        args.css_data.as_deref(),
    ) {
        return GenerationOutcome {
            report: report::render_errors(problems, options.format),
            status: ExitStatus::Error,
        };
    }
    let outcome = run_job(job, options);
    if options.check || outcome.status == ExitStatus::Error {
        return outcome;
    }
    match write_custom_data(args, std::slice::from_ref(job)) {
        Ok(()) => outcome,
        Err(errors) => GenerationOutcome {
            report: [
                outcome.report,
                report::render_errors(errors.iter().map(GenerationError), options.format),
            ]
            .into_iter()
            .collect(),
            status: ExitStatus::Error,
        },
    }
}

struct OutputPath<'a> {
    name: &'a str,
    path: PathBuf,
    resolved: PathBuf,
}

impl<'a> OutputPath<'a> {
    fn new(name: &'a str, path: PathBuf) -> Result<Self, JobError> {
        let resolved = resolved_output(&path)?;
        Ok(Self { name, path, resolved })
    }

    fn collision(&self, other: &Self) -> Option<JobError> {
        paths::overlap(&self.resolved, &other.resolved).then(|| JobError::CustomDataOverlap {
            flag: self.name.to_owned(),
            path: self.path.clone(),
            other: other.name.to_owned(),
            output: other.path.clone(),
        })
    }
}

fn resolved_output(path: &Path) -> Result<PathBuf, JobError> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    absolute.components().try_fold(PathBuf::new(), resolve_component)
}

fn resolve_component(base: PathBuf, component: Component<'_>) -> Result<PathBuf, JobError> {
    if component == Component::ParentDir {
        return Ok(base.parent().map(Path::to_owned).unwrap_or(base));
    }
    let next = base.join(component);
    // A missing component may be created later, when a dangling link could acquire a new target.
    match std::fs::canonicalize(&next) {
        Ok(real) => Ok(real),
        Err(source) if std::fs::symlink_metadata(&next).is_ok_and(|meta| meta.is_symlink()) => {
            Err(JobError::OutputLink { path: next, cause: (&source).into() })
        }
        Err(_) => Ok(next),
    }
}

fn check_custom_data_outputs<'a>(
    jobs: impl Iterator<Item = (&'a str, &'a Job)>,
    html: Option<&Path>,
    css: Option<&Path>,
) -> Result<(), Vec<JobError>> {
    if html.is_none() && css.is_none() {
        return Ok(());
    }
    let custom_data: Vec<_> = [("--vscode-data", html), ("--css-data", css)]
        .into_iter()
        .filter_map(|(flag, path)| path.map(|path| OutputPath::new(flag, path.to_owned())))
        .collect::<Result<_, _>>()
        .map_err(|error| vec![error])?;
    let rust: Vec<_> = jobs
        .flat_map(|(name, job)| job.output_paths().map(move |path| OutputPath::new(name, path)))
        .collect::<Result<_, _>>()
        .map_err(|error| vec![error])?;
    let problems: Vec<_> = custom_data
        .iter()
        .enumerate()
        .flat_map(|(i, output)| {
            rust.iter()
                .chain(custom_data.iter().take(i))
                .filter_map(|other| output.collision(other))
        })
        .collect();
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}

fn overlapping_jobs(
    config: &Path,
    earlier: &OutputPath<'_>,
    later: &OutputPath<'_>,
) -> Option<JobError> {
    if earlier.name == later.name || !paths::overlap(&later.resolved, &earlier.resolved) {
        return None;
    }
    let nested = if paths::inside(&later.resolved, &earlier.resolved) { later } else { earlier };
    Some(JobError::Overlap {
        config: config.to_path_buf(),
        first: earlier.name.to_owned(),
        second: later.name.to_owned(),
        output: nested.path.clone(),
    })
}

/// Every two entries of `named`, from the config file `config`, where one
/// writes a path the other writes too or one inside it.
pub(crate) fn overlaps(config: &Path, named: &[(String, Job)]) -> Vec<JobError> {
    let outputs = named
        .iter()
        .flat_map(|(name, job)| job.output_paths().map(move |path| OutputPath::new(name, path)))
        .collect::<Result<Vec<_>, _>>();
    let outputs = match outputs {
        Ok(outputs) => outputs,
        Err(problem) => return vec![problem],
    };
    outputs
        .iter()
        .enumerate()
        .flat_map(|(at, later)| {
            outputs
                .iter()
                .take(at)
                .filter_map(move |earlier| overlapping_jobs(config, earlier, later))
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

fn flag_job(input: &ManifestFlags<'_>, args: &Generate) -> Result<Job, Vec<JobError>> {
    let layout = match input.layout {
        FlagLayout::File => Layout::File,
        FlagLayout::Modules => Layout::Modules,
        FlagLayout::Features { .. } => Layout::Features,
    };
    Job::prepare(
        JobInputs {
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
        },
        read_module_name,
    )
    .map(|job| job.cache(args.cache.clone().map(Cache::new)))
    .map_err(|problems| {
        problems
            .into_iter()
            .map(|problem| JobError::Flags { problem: Nested(Box::new(problem)) })
            .collect()
    })
}

/// Writes or checks the plan of `job`.
fn run_job(job: &Job, options: RunOptions) -> GenerationOutcome {
    let result = changes::plan(job).and_then(|changes| {
        apply_unless_checking(&changes, options).map_err(Errors::from).map(|()| changes)
    });
    match result {
        Ok(changes) => {
            let report = options.report(&changes);
            GenerationOutcome {
                report: Report { stdout: report.lines, stderr: report.stderr },
                status: report.status,
            }
        }
        Err(errors) => GenerationOutcome {
            report: report::render_errors(errors.iter().map(GenerationError), options.format),
            status: ExitStatus::Error,
        },
    }
}

/// Writes `changes`, unless the run only checks.
fn apply_unless_checking(changes: &CodegenChanges, options: RunOptions) -> Result<(), Error> {
    if options.check { Ok(()) } else { changes::apply(changes) }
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
fn write_custom_data(flags: &Generate, jobs: &[Job]) -> Result<(), Errors> {
    custom_data_files(flags.vscode_data.as_ref(), flags.css_data.as_ref(), jobs)?
        .iter()
        .try_for_each(|(path, text)| write_file(path, text).map_err(Errors::from))
}

/// The text of the `--vscode-data` and `--css-data` files that were asked for,
/// from the elements of every manifest of `jobs` under their renamed tags.
pub(crate) fn custom_data_files(
    html: Option<&PathBuf>,
    css: Option<&PathBuf>,
    jobs: &[Job],
) -> Result<Vec<(PathBuf, String)>, Errors> {
    if html.is_none() && css.is_none() {
        return Ok(Vec::new());
    }
    let elements: Vec<sofi::__private::CustomDataElement> = jobs
        .iter()
        .flat_map(Job::custom_data_elements)
        .map(|elements| elements.generate())
        .collect::<Result<Vec<_>, Errors>>()?
        .iter()
        .flat_map(|generated| CustomDataElements::from(generated).0)
        .collect();
    Ok([(html, html_data(&elements)), (css, css_data(&elements))]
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
fn attribute_data(attribute: &sofi::__private::CustomDataAttribute) -> serde_json::Value {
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
pub(crate) fn read_module_name(manifest: &Path) -> String {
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

    #[cfg(unix)]
    #[test]
    fn resolves_a_link_after_an_absent_directory_and_before_a_parent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("real/nested")).unwrap();
        std::os::unix::fs::symlink("real/nested", root.join("alias")).unwrap();

        let direct = root.join("real/output.rs");
        let through_alias = root.join("absent/../alias/../output.rs");
        assert_eq!(
            super::resolved_output(&through_alias).unwrap(),
            super::resolved_output(&direct).unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_an_output_below_a_dangling_link() {
        let temp = tempfile::tempdir().unwrap();
        let link = std::fs::canonicalize(temp.path()).unwrap().join("alias");
        std::os::unix::fs::symlink("missing", &link).unwrap();
        let errors = super::check_custom_data_outputs(
            std::iter::empty(),
            Some(&link.join("editor.json")),
            None,
        )
        .unwrap_err();
        assert_eq!(
            errors,
            [super::JobError::OutputLink { path: link, cause: sofi_core::file::Cause::NOT_FOUND }]
        );
    }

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
