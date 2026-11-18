//! `sofi gen` from the config file, as the shell serves it: the jobs the core
//! planned become generator jobs, are checked against each other and planned;
//! what each would write goes back as data. Nothing is written here.

use std::path::Path;

use sofi::Cache;
use sofi_core::{
    config::together,
    exchange::{CodegenChanges, CodegenRequest, CodegenResponse, Editor, Library},
    report::Format,
};

use super::{
    changes, editor_files,
    job::{Entry, Job},
    overlaps, report,
};
use crate::{
    error::{Error as JobError, Nested},
    render::CoreError,
};

/// What the generator makes of the jobs of `request`, reading dependency types from `cache`;
/// the lines of every problem when the jobs cannot be run.
pub(crate) fn run(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<CodegenResponse, Vec<String>> {
    let format = request.format;
    let refused = |problems: Vec<JobError>| report::rendered(problems, format).stderr;
    match named(request, cache) {
        Err(problems) => Err(refused(problems)),
        Ok(named) => match overlaps(&request.config, &named) {
            overlapping if overlapping.is_empty() => Ok(ran(&named, &request.editor, format)),
            overlapping => Err(refused(overlapping)),
        },
    }
}

/// Every job planned, then the editor files when all of them were.
fn ran(named: &[(String, Job)], editor: &Editor, format: Format) -> CodegenResponse {
    let jobs: Vec<Job> = named.iter().map(|(_, job)| job.clone()).collect();
    let planned: Vec<_> = jobs.iter().map(|job| planned(job, format)).collect();
    let editor = if planned.iter().any(Result::is_err) {
        Ok(Vec::new())
    } else {
        editor_files(editor.vscode.as_ref(), editor.css.as_ref(), &jobs)
            .map_err(|errors| drawn(errors, format))
    };
    CodegenResponse { jobs: planned, editor }
}

/// The generator job of each core job, or every problem with them.
fn named(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<Vec<(String, Job)>, Vec<JobError>> {
    together(request.jobs.iter().map(|job| {
        generator_job(job)
            .map(|generated| (job.name.clone(), generated.cache(cache.cloned())))
            .map_err(|problems| of_job_entry(&request.config, &job.name, problems))
    }))
}

/// The generator job of `job`: its manifest is the `customElements` of the
/// library, which must stay inside it.
fn generator_job(job: &Library) -> Result<Job, Vec<JobError>> {
    let manifest = sofi::package_file(&job.dir, &job.custom_elements)
        .ok_or_else(|| JobError::NoCustomElements { path: job.dir.join("package.json") })
        .map_err(|problem| vec![problem])?;
    Job::try_from(Entry {
        manifests: vec![manifest],
        settings: job.settings.clone(),
        pins: Some(job.pins.clone()),
    })
}

/// `problems` of the dependency `name` of the config file `config`, as problems
/// of the project.
pub(crate) fn of_job_entry(config: &Path, name: &str, problems: Vec<JobError>) -> Vec<JobError> {
    problems
        .into_iter()
        .map(|problem| JobError::Entry {
            path: config.to_path_buf(),
            name: name.to_owned(),
            problem: Nested(Box::new(problem)),
        })
        .collect()
}

/// What `job` would change, or the lines of what stops it.
fn planned(job: &Job, format: Format) -> Result<CodegenChanges, Vec<String>> {
    changes::of(job).map_err(|errors| drawn(errors, format))
}

/// The lines of the errors of the generator.
fn drawn(errors: impl IntoIterator<Item = sofi::Error>, format: Format) -> Vec<String> {
    report::rendered(errors.into_iter().map(CoreError::from), format).stderr
}

#[cfg(test)]
mod tests {

    use sofi_core::codegen::{Backend, CodegenSettings, Layout};

    use super::*;

    /// A job of the library `lib` whose manifest is the `custom_elements` field.
    fn job(name: &str, lib: &str, custom_elements: &str) -> Library {
        Library {
            name: name.into(),
            dir: lib.into(),
            custom_elements: custom_elements.into(),
            settings: CodegenSettings {
                output: "out.rs".into(),
                types: None,
                backend: Backend::Html,
                layout: Layout::File,
                only: Vec::new(),
                except: Vec::new(),
                rename: Vec::new(),
            },
            pins: sofi_core::pin::Pins::default(),
        }
    }

    fn request(jobs: Vec<Library>) -> CodegenRequest {
        let (config, editor, format) = ("sofi.toml".into(), Editor::default(), Format::Text);
        CodegenRequest { config, jobs, editor, format }
    }

    #[test]
    fn a_manifest_field_that_leaves_the_package_is_a_problem_of_the_entry() {
        let response = run(&request(vec![job("a", "lib/a", "../b/cem.json")]), None);

        assert_eq!(
            response,
            Err(vec![
                "  × cannot use the entry a of sofi.toml".into(),
                "  ╰─▶   × lib/a/package.json has no customElements field inside the package"
                    .into(),
                String::new(),
            ])
        );
    }

    #[test]
    fn entries_that_write_the_same_file_are_refused_together() {
        let jobs = vec![job("a", "lib/a", "cem.json"), job("b", "lib/b", "cem.json")];
        let response = run(&request(jobs), None);

        assert_eq!(
            response,
            Err(vec![
                "  × the entries a and b both write out.rs".into(),
                "  help: give each entry its own output".into(),
            ])
        );
    }
}
