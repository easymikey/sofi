//! Plans Rust modules and custom data for the libraries in the config file.

use std::{path::Path, sync::Arc};

use sofi::Cache;
use sofi_core::{
    exchange::{CodegenRequest, CodegenResponse, CustomDataOutputs, GenerationJob},
    validated::{self, NonEmptyVec},
};

use crate::error::{Error as JobError, Nested};
use crate::generate::{
    CheckedCustomDataOutputs, changes, check_custom_data_outputs, custom_data_files,
    job::{Job, JobInputs},
    output_path_errors, read_module_name, report,
};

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
        Ok(named_jobs) => match output_path_errors(&request.config, &named_jobs) {
            path_errors if path_errors.is_empty() => {
                let verified = check_custom_data_outputs(
                    named_jobs.iter().map(|(name, job)| (name.as_str(), job)),
                    request.custom_data.html.as_deref(),
                    request.custom_data.css.as_deref(),
                    true,
                )
                .map_err(|problems| error_lines(problems.into_vec()))?;
                Ok(plan_outputs(&named_jobs, &verified))
            }
            path_errors => Err(error_lines(path_errors)),
        },
    }
}

/// Plans custom data files once all Rust outputs have been planned.
pub(crate) fn plan_outputs(
    named_jobs: &[(String, Job)],
    verified: &CheckedCustomDataOutputs,
) -> CodegenResponse {
    let custom_data: &CustomDataOutputs = &verified.custom_data;
    let outputs = sofi::Codegen::outputs(
        named_jobs.iter().map(|(_, job)| job.plan()),
        custom_data.html.is_some() || custom_data.css.is_some(),
    );
    let (job_results, element_batches): (Vec<_>, Vec<_>) = named_jobs
        .iter()
        .zip(outputs)
        .map(|((_, job), output)| match output {
            Ok((files, data)) => (changes::plan(job, files).map_err(Arc::new), data.0),
            Err(errors) => (Err(Arc::new(errors)), Vec::new()),
        })
        .unzip();
    let files = if job_results.iter().any(Result::is_err) {
        Vec::new()
    } else {
        custom_data_files(custom_data, &element_batches)
    };
    CodegenResponse { jobs: job_results, custom_data_files: Ok(files) }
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
        Arc::new(sofi::used::UsedMentions::scan_project_paths(
            root,
            request.skip_vendor_dir.as_deref(),
            &request.scan,
        ))
    });
    validated::collect(
        request.jobs.iter().map(|entry| configure_job(request, entry, cache, mentions.as_ref())),
    )
    .map_err(NonEmptyVec::into_vec)
}

fn configure_job(
    request: &CodegenRequest,
    entry: &GenerationJob,
    cache: Option<&Cache>,
    mentions: Option<&Arc<sofi::used::UsedMentions>>,
) -> Result<(String, Job), NonEmptyVec<JobError>> {
    let job = manifest_job(entry)
        .map_err(|problems| entry_errors(&request.config, &entry.name, problems))?
        .cache(cache.cloned())
        .used_in(mentions.filter(|_| request.used || entry.settings.used).cloned())
        .bundle_url(request.bundle_url.clone());
    Ok((entry.name.clone(), job))
}

/// Builds a job from the manifest named by the library’s `customElements` field.
fn manifest_job(entry: &GenerationJob) -> Result<Job, NonEmptyVec<JobError>> {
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
        NonEmptyVec::try_from_iter(problems)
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
    use std::sync::Arc;

    use sofi::used::{SourceFile, SourceKind, UsedMentions};
    use sofi_core::{
        codegen::{Backend, CodegenSettings, Layout},
        exchange::{CodegenRequest, CustomDataOutputs, GenerationJob},
        report::Format,
    };

    use crate::generate::{
        CheckedCustomDataOutputs,
        configured::{manifest_job, plan, plan_outputs},
    };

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
            scan: Vec::new(),
            bundle_url: None,
        }
    }

    #[rstest::rstest]
    #[case::single_file(Layout::File, "kit.rs")]
    #[case::split_modules(Layout::Modules, "kit")]
    fn editor_data_uses_emitted_tags_without_script_only_dependencies(
        #[case] layout: Layout,
        #[case] output: &str,
    ) {
        let mut job = library("kit", "../../tests/fixtures/sync-kit", "dist/custom-elements.json");
        job.settings.layout = layout;
        job.settings.output = output.into();
        job.settings.only = vec!["x-button".parse().unwrap()];
        job.settings.rename = vec!["x-*=app-*".parse().unwrap()];
        let mut request = request(vec![job]);
        request.custom_data.html = Some("editor.json".into());
        let response = plan(&request, None).unwrap();
        assert!(response.jobs[0].is_ok(), "{:?}", response.jobs);
        let files = response.custom_data_files.unwrap();
        let data: serde_json::Value = serde_json::from_str(&files[0].1).unwrap();
        assert_eq!(
            data["tags"],
            serde_json::json!([{"name":"app-button", "description":"", "attributes":[]}])
        );
    }

    #[rstest::rstest]
    #[case::html_short_name(Backend::Html, &["ui-listeners"])]
    #[case::dioxus_reserves_listeners(Backend::Dioxus, &[])]
    fn editor_data_follows_backend_specific_used_selection(
        #[case] backend: Backend,
        #[case] expected: &[&str],
    ) {
        let mut entry = library("kit", "../../tests/fixtures", "stripped-helpers.json");
        entry.settings.backend = backend;
        entry.settings.strip_prefix = Some("ui-".into());
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: "Listeners".into() }]);
        let job = manifest_job(&entry).unwrap().used_in(Some(Arc::new(mentions)));
        let outputs = CheckedCustomDataOutputs {
            custom_data: CustomDataOutputs { html: Some("tags.json".into()), css: None },
        };
        let response = plan_outputs(&[(entry.name, job)], &outputs);
        assert!(response.jobs[0].is_ok(), "{:?}", response.jobs);
        let files = response.custom_data_files.unwrap();
        let data: serde_json::Value = serde_json::from_str(&files[0].1).unwrap();
        let tags: Vec<_> = data["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tag| tag["name"].as_str().unwrap())
            .collect();
        assert_eq!(tags, expected);
    }

    #[test]
    fn a_failed_job_suppresses_editor_data_for_the_entire_batch() {
        let mut missing = library("missing", "../../tests/fixtures", "missing.json");
        missing.settings.output = "missing.rs".into();
        let mut request =
            request(vec![library("button", "../../tests/fixtures", "button.json"), missing]);
        request.custom_data.css = Some("editor.json".into());
        let response = plan(&request, None).unwrap();
        assert!(matches!(response.jobs.as_slice(), [Ok(_), Err(_)]));
        assert_eq!(response.custom_data_files.unwrap(), []);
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
                "        help: Set customElements in package.json to a manifest inside the package."
                    .into(),
                "              Run `sofi explain SOFI0528` for details.".into(),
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
                "        Run `sofi explain SOFI0517` for details.".into(),
            ])
        );
    }
}
