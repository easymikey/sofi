//! Plans Rust modules and custom data for the libraries in the config file.

use std::{path::Path, sync::Arc};

use sofi::Cache;
use sofi_core::{
    exchange::{CodegenRequest, CodegenResponse, CustomDataOutputs, GenerationJob},
    validated::{NonEmptyVec, collect_validated},
};

use super::{
    VerifiedOutputs, changes, check_custom_data_outputs, custom_data_files,
    job::{Job, JobInputs},
    overlaps, read_module_name, report,
};
use crate::error::{Error as JobError, Nested};

/// What the generator makes of the jobs of `request`, reading dependency types from `cache`;
/// the lines of every problem of the shell's own when the jobs cannot be run.
pub(crate) fn plan(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<CodegenResponse, Vec<String>> {
    let format = request.format;
    let error_lines = |problems: Vec<JobError>| report::render_errors(problems, format).stderr;
    match jobs(request, cache) {
        Err(problems) => Err(error_lines(problems)),
        Ok(named) => match overlaps(&request.config, &named) {
            overlapping if overlapping.is_empty() => {
                let verified = check_custom_data_outputs(
                    named.iter().map(|(name, job)| (name.as_str(), job)),
                    request.custom_data.html.as_deref(),
                    request.custom_data.css.as_deref(),
                    true,
                )
                .map_err(|problems| error_lines(problems.into_vec()))?;
                Ok(plan_outputs(&named, &verified))
            }
            overlapping => Err(error_lines(overlapping)),
        },
    }
}

/// Plans custom data files once all Rust outputs have been planned.
pub(crate) fn plan_outputs(named: &[(String, Job)], verified: &VerifiedOutputs) -> CodegenResponse {
    let custom_data: &CustomDataOutputs = &verified.custom_data;
    let jobs: Vec<Job> = named.iter().map(|(_, job)| job.clone()).collect();
    let planned: Vec<_> = jobs.iter().map(|job| changes::plan(job).map_err(Arc::new)).collect();
    let custom_data_files = if planned.iter().any(Result::is_err) {
        Ok(Vec::new())
    } else {
        custom_data_files(custom_data.html.as_ref(), custom_data.css.as_ref(), &jobs)
            .map_err(Arc::new)
    };
    CodegenResponse { jobs: planned, custom_data_files }
}

/// Builds one job per configured library and collects dependency errors.
pub(crate) fn jobs(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<Vec<(String, Job)>, Vec<JobError>> {
    let needs_scan = request.used || request.jobs.iter().any(|entry| entry.settings.used);
    let mentions = needs_scan.then(|| {
        let root = request
            .config
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Arc::new(sofi::used::UsedMentions::scan_project(root, request.skip_vendor_dir.as_deref()))
    });
    collect_validated(
        request.jobs.iter().map(|entry| build_job(request, entry, cache, mentions.as_ref())),
    )
    .map_err(NonEmptyVec::into_vec)
}

fn build_job(
    request: &CodegenRequest,
    entry: &GenerationJob,
    cache: Option<&Cache>,
    mentions: Option<&Arc<sofi::used::UsedMentions>>,
) -> Result<(String, Job), NonEmptyVec<JobError>> {
    let job = prepare_job(entry)
        .map_err(|problems| entry_errors(&request.config, &entry.name, problems))?;
    let job = job.cache(cache.cloned());
    let job = apply_used_filter(job, request.used || entry.settings.used, mentions);
    let job = apply_bundle_url(job, request.bundle_url.as_deref());
    Ok((entry.name.clone(), job))
}

fn apply_used_filter(
    job: Job,
    active: bool,
    mentions: Option<&Arc<sofi::used::UsedMentions>>,
) -> Job {
    if !active {
        return job;
    }
    mentions.map(|m| job.clone().used_in(Arc::clone(m))).unwrap_or(job)
}

fn apply_bundle_url(job: Job, bundle_url: Option<&str>) -> Job {
    match bundle_url {
        Some(url) => job.bundle_url(url.to_owned()),
        None => job,
    }
}

/// Builds a job from the manifest named by the library’s `customElements` field.
fn prepare_job(entry: &GenerationJob) -> Result<Job, NonEmptyVec<JobError>> {
    let manifest = entry
        .custom_elements
        .parse::<sofi::PackagePath>()
        .ok()
        .map(|target| target.join_under(&entry.dir))
        .ok_or_else(|| {
            NonEmptyVec::from(JobError::NoCustomElements { path: entry.dir.join("package.json") })
        })?;
    Job::prepare(
        JobInputs {
            manifests: vec![manifest],
            settings: entry.settings.clone(),
            pins: Some(entry.pins.clone()),
        },
        read_module_name,
    )
    .map_err(|problems| {
        NonEmptyVec::from_iter_non_empty(problems)
            .unwrap_or_else(|| NonEmptyVec::from(JobError::MissingOutput))
    })
}

/// `problems` of the dependency `name` of the config file `config`, as problems
/// of the project.
fn entry_errors(
    config: &Path,
    name: &str,
    problems: NonEmptyVec<JobError>,
) -> NonEmptyVec<JobError> {
    problems.map(|problem| JobError::Entry {
        path: config.to_path_buf(),
        name: name.to_owned(),
        problem: Nested(Box::new(problem)),
    })
}

#[cfg(test)]
mod tests {
    use sofi_core::report::Format;

    use sofi_core::codegen::{Backend, CodegenSettings, Layout};

    use super::*;

    /// A configured library whose package.json points to `custom_elements`.
    fn library(name: &str, lib: &str, custom_elements: &str) -> GenerationJob {
        GenerationJob {
            name: name.into(),
            dir: lib.into(),
            custom_elements: custom_elements.into(),
            settings: CodegenSettings {
                output: "out.rs".into(),
                types: None,
                backend: Backend::Html,
                loader: sofi::Loader::ImportMap,
                layout: Layout::File,
                only: Vec::new(),
                except: Vec::new(),
                rename: Vec::new(),
                strip_prefix: None,
                meta: false,
                serde: false,
                tokens: Vec::new(),
                used: false,
                import_base: None,
            },
            pins: sofi_core::pin::Pins::default(),
        }
    }

    fn request(jobs: Vec<GenerationJob>) -> CodegenRequest {
        let (config, custom_data, format) =
            ("sofi.toml".into(), CustomDataOutputs::default(), Format::Text);
        CodegenRequest {
            config,
            jobs,
            custom_data,
            format,
            used: false,
            skip_vendor_dir: None,
            bundle_url: None,
        }
    }

    #[test]
    fn a_manifest_field_that_leaves_the_package_is_a_problem_of_the_entry() {
        let response = plan(&request(vec![library("a", "lib/a", "../b/cem.json")]), None);

        assert_eq!(
            response.err(),
            Some(vec![
                "  × cannot use the entry a of sofi.toml".into(),
                "  ╰─▶   × lib/a/package.json has no customElements field inside the package"
                    .into(),
                String::new(),
            ])
        );
    }

    #[test]
    fn entries_that_write_the_same_file_are_refused_together() {
        let jobs = vec![library("a", "lib/a", "cem.json"), library("b", "lib/b", "cem.json")];
        let response = plan(&request(jobs), None);

        assert_eq!(
            response.err(),
            Some(vec![
                "  × the entries a and b both write out.rs".into(),
                "  help: give each entry its own output".into(),
            ])
        );
    }
}
