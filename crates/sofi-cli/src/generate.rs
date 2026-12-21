//! `sofi gen`: write or check the Rust modules of each job, and the editor
//! custom data.

pub(crate) mod changes;
pub(crate) mod configured;
pub(crate) mod job;
pub(crate) mod report;

use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use crate::error::{Error as JobError, Nested};
use job::{Job, JobInputs, Layout};
use sofi::{
    Cache,
    custom_data::{CustomDataAttribute, CustomDataElement},
};
use sofi_core::{
    codegen,
    exchange::{CustomDataOutputs, RunOptions},
    package_json::PackageJson,
    paths,
    report::Report,
};

use sofi_core::{
    cli::Generate,
    validated::{self, NonEmptyVec, Validated},
};

/// Checked generation inputs. Config entries get their layouts when the plan reads them.
enum GenerationInput<'a> {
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

fn check_generation_input(args: &Generate) -> Result<GenerationInput<'_>, Vec<JobError>> {
    if args.uses_config_jobs() {
        return Ok(GenerationInput::Config);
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
    Ok(GenerationInput::Manifests(ManifestFlags { first, rest, output, layout }))
}

/// Runs explicit generation. Config generation goes through the core's plan.
pub(crate) fn generate_from_flags(args: &Generate) -> Option<Report> {
    let result = match check_generation_input(args) {
        Ok(GenerationInput::Config) => return None,
        Ok(GenerationInput::Manifests(input)) => job_from_flags(&input, args).map(|job| {
            let options = RunOptions {
                check: args.check,
                features: matches!(input.layout, FlagLayout::Features { print: true }),
                format: args.format,
            };
            plan_manifest_generation(job, args, options)
        }),
        Err(problems) => Err(problems),
    };
    Some(result.unwrap_or_else(|problems| report::render_errors(problems, args.format)))
}

fn plan_manifest_generation(job: Job, args: &Generate, options: RunOptions) -> Report {
    let selected_job = job.used_in(
        args.used.then(|| Arc::new(sofi::used::UsedMentions::scan_project(Path::new("."), None))),
    );
    let requested =
        CustomDataOutputs { html: args.vscode_data.clone(), css: args.css_data.clone() };
    let jobs = std::iter::once(("--output", &selected_job));
    let verified = match check_custom_data_outputs(jobs, &requested) {
        Ok(outputs) => outputs.filter(|_| !options.check),
        Err(problems) => return report::render_errors(problems.into_vec(), options.format),
    };
    let response = configured::plan_outputs(&[(String::from("--output"), selected_job)], verified);
    options.report_response(response)
}

#[derive(Debug)]
struct CheckedCustomDataOutputs<'a> {
    paths: &'a CustomDataOutputs,
}

struct OutputPath<'a> {
    name: &'a str,
    path: Cow<'a, Path>,
    resolved: PathBuf,
}

impl<'a> OutputPath<'a> {
    fn new(name: &'a str, path: impl Into<Cow<'a, Path>>) -> Result<Self, JobError> {
        let path = path.into();
        let resolved = resolved_output(&path)?;
        Ok(Self { name, path, resolved })
    }

    fn collision(&self, other: &Self) -> Option<JobError> {
        paths::overlap(&self.resolved, &other.resolved).then(|| JobError::CustomDataOverlap {
            flag: self.name.to_owned(),
            path: self.path.to_path_buf(),
            other: other.name.to_owned(),
            output: other.path.to_path_buf(),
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

fn check_custom_data_outputs<'jobs, 'data>(
    jobs: impl Iterator<Item = (&'jobs str, &'jobs Job)>,
    paths: &'data CustomDataOutputs,
) -> Validated<Option<CheckedCustomDataOutputs<'data>>, JobError> {
    let CustomDataOutputs { html, css } = paths;
    if html.is_none() && css.is_none() {
        return Ok(None);
    }
    let custom_paths = validated::collect(
        [("--vscode-data", html.as_deref()), ("--css-data", css.as_deref())]
            .into_iter()
            .filter_map(|(flag, path)| {
                path.map(|path| OutputPath::new(flag, path).map_err(NonEmptyVec::from))
            }),
    );
    let rust_paths = validated::collect(jobs.flat_map(|(name, job)| {
        job.output_paths().map(move |path| OutputPath::new(name, path).map_err(NonEmptyVec::from))
    }));
    let (custom_data, rust) = validated::zip(custom_paths, rust_paths)?;
    let collisions = custom_data.iter().enumerate().flat_map(|(i, output)| {
        rust.iter().chain(custom_data.iter().take(i)).filter_map(|other| output.collision(other))
    });
    match NonEmptyVec::try_from_iter(collisions) {
        None => Ok(Some(CheckedCustomDataOutputs { paths })),
        Some(problems) => Err(problems),
    }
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
        output: nested.path.to_path_buf(),
    })
}

/// Collects path resolution errors and overlapping outputs across configured jobs.
pub(crate) fn output_path_errors(config: &Path, named_jobs: &[(String, Job)]) -> Vec<JobError> {
    let (resolved, unresolved): (Vec<_>, Vec<_>) = named_jobs
        .iter()
        .flat_map(|(name, job)| job.output_paths().map(move |path| OutputPath::new(name, path)))
        .partition(Result::is_ok);
    let outputs: Vec<_> = resolved.into_iter().filter_map(Result::ok).collect();
    let errors = unresolved.into_iter().filter_map(Result::err);
    errors
        .chain(outputs.iter().enumerate().flat_map(|(at, later)| {
            outputs
                .iter()
                .take(at)
                .filter_map(move |earlier| overlapping_jobs(config, earlier, later))
        }))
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
        ("--meta", args.bindings.meta),
        ("--serde", args.bindings.serde),
        ("--tokens", !args.tokens.is_empty()),
    ]
    .into_iter()
    .filter(|(_, given)| *given)
    .map(|(flag, _)| JobError::FlagWithConfig { flag })
    .collect()
}

fn job_from_flags(input: &ManifestFlags<'_>, args: &Generate) -> Result<Job, Vec<JobError>> {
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
                meta: args.bindings.meta,
                serde: args.bindings.serde,
                tokens: args.tokens.clone(),
                used: args.used,
                import_base: None,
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

/// The text of the `--vscode-data` and `--css-data` files that were asked for,
/// from the selected elements of all successful jobs under their renamed tags.
fn custom_data_files(
    paths: &CustomDataOutputs,
    batches: &[Vec<CustomDataElement>],
) -> Vec<(PathBuf, String)> {
    paths
        .html
        .iter()
        .map(|path| (path, html_data(batches.iter().flatten())))
        .chain(paths.css.iter().map(|path| (path, css_data(batches.iter().flatten()))))
        .map(|(path, value)| (path.clone(), format!("{value:#}\n")))
        .collect()
}

/// VS Code `html.customData`: tags with their attributes and literal values.
fn html_data<'a>(elements: impl Iterator<Item = &'a CustomDataElement>) -> serde_json::Value {
    let tags: Vec<serde_json::Value> = elements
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
fn attribute_data(attribute: &CustomDataAttribute) -> serde_json::Value {
    let values: Vec<serde_json::Value> =
        attribute.values.iter().map(|value| serde_json::json!({ "name": value })).collect();
    serde_json::json!({
        "name": attribute.name,
        "description": attribute.description.as_deref().unwrap_or_default(),
        "values": values,
    })
}

/// The `::part()` pseudo-elements of `element` for `css.customData`.
fn part_data(element: &CustomDataElement) -> impl Iterator<Item = serde_json::Value> + '_ {
    element.parts.iter().map(move |item| {
        serde_json::json!({
            "name": format!("::part({})", item.name),
            "description": format!("{}: {}", element.tag, item.description),
        })
    })
}

/// VS Code `css.customData`: custom properties and `::part()` pseudo-elements.
fn css_data<'a>(
    elements: impl Iterator<Item = &'a CustomDataElement> + Clone,
) -> serde_json::Value {
    let properties: Vec<serde_json::Value> = elements
        .clone()
        .flat_map(|element| &element.css_properties)
        .map(|item| serde_json::json!({ "name": item.name, "description": item.description }))
        .collect();
    let parts: Vec<serde_json::Value> = elements.flat_map(part_data).collect();
    serde_json::json!({ "version": 1.1, "properties": properties, "pseudoElements": parts })
}

/// The module name of `manifest`, from the package.json beside it.
pub(crate) fn read_module_name(manifest: &Path) -> String {
    module_name(
        manifest,
        crate::shell::read_text(manifest.with_file_name("package.json")).ok().as_deref(),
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
    use std::path::Path;

    use clap::Parser as _;
    use rstest::rstest;
    #[cfg(unix)]
    use sofi_core::exchange::CustomDataOutputs;
    use sofi_core::{Cli, Subcommand, report::ExitStatus};

    use crate::generate::{generate_from_flags, module_name};

    #[rstest]
    #[case::drift("css.json", ExitStatus::Failure)]
    #[case::collision("button.rs", ExitStatus::Error)]
    fn check_validates_editor_paths_without_planning_writes(
        #[case] css: &str,
        #[case] expected: ExitStatus,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let cli = Cli::try_parse_from(["sofi", "gen", "--check"]).unwrap();
        let Subcommand::Generate(mut args) = cli.command else { panic!("expected gen") };
        args.manifests = vec!["../../tests/fixtures/button.json".into()];
        args.output = Some(temp.path().join("button.rs"));
        // Clap rejects these flags together, but callers can supply them directly.
        args.vscode_data = Some(temp.path().join("editor.json"));
        args.css_data = Some(temp.path().join(css));

        let report = generate_from_flags(&args).unwrap();
        assert_eq!(report.status, expected, "{:?}", report.stderr);
        assert!(report.changes.is_empty());
    }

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
            crate::generate::resolved_output(&through_alias).unwrap(),
            crate::generate::resolved_output(&direct).unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_an_output_below_a_dangling_link() {
        let temp = tempfile::tempdir().unwrap();
        let link_a = std::fs::canonicalize(temp.path()).unwrap().join("alias-a");
        let link_b = std::fs::canonicalize(temp.path()).unwrap().join("alias-b");
        std::os::unix::fs::symlink("missing", &link_a).unwrap();
        std::os::unix::fs::symlink("missing", &link_b).unwrap();
        let errors = crate::generate::check_custom_data_outputs(
            std::iter::empty(),
            &CustomDataOutputs {
                html: Some(link_a.join("editor.json")),
                css: Some(link_b.join("css.json")),
            },
        )
        .unwrap_err()
        .into_vec();
        assert_eq!(
            errors,
            [
                crate::generate::JobError::OutputLink {
                    path: link_a,
                    cause: sofi_core::file::Cause::NOT_FOUND
                },
                crate::generate::JobError::OutputLink {
                    path: link_b,
                    cause: sofi_core::file::Cause::NOT_FOUND
                },
            ]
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
