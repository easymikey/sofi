//! `sofi gen` from the config file, as the shell serves it: the jobs the core
//! planned become generator jobs, are checked against each other and planned;
//! what each would write goes back as data. Nothing is written here.

use std::path::Path;

use sofi::Cache;
use sofi_core::{
    config::together,
    exchange::{Answer, Asked, Editor, Effect, Kind, Library},
    report::Format,
};

use super::{
    editor_files,
    job::{Entry, Job},
    module, overlaps,
    report::{self, FeatureOutput, Mode, View, Warnings},
};
use crate::{
    error::{Error as JobError, Nested},
    render::CoreError,
};

/// What the generator makes of the jobs of `asked`, reading dependency types from `cache`.
pub(crate) fn run(asked: &Asked, cache: Option<&Cache>) -> Answer {
    let format = asked.format;
    let refused =
        |problems: Vec<JobError>| Answer::Refused(report::rendered(problems, format).stderr);
    match named(asked, cache) {
        Err(problems) => refused(problems),
        Ok(named) => match overlaps(&asked.config, &named) {
            overlapping if overlapping.is_empty() => ran(&named, &asked.editor, format),
            overlapping => refused(overlapping),
        },
    }
}

/// Every job planned, then the editor files when all of them were.
fn ran(named: &[(String, Job)], editor: &Editor, format: Format) -> Answer {
    let jobs: Vec<Job> = named.iter().map(|(_, job)| job.clone()).collect();
    let planned: Vec<_> = jobs.iter().map(|job| planned(job, format)).collect();
    let editor = if planned.iter().any(Result::is_err) {
        Ok(Vec::new())
    } else {
        editor_files(editor.vscode.as_ref(), editor.css.as_ref(), &jobs)
            .map_err(|errors| drawn(errors, format))
    };
    Answer::Ran { jobs: planned, editor }
}

/// The generator job of each core job, or every problem with them.
fn named(asked: &Asked, cache: Option<&Cache>) -> Result<Vec<(String, Job)>, Vec<JobError>> {
    together(asked.jobs.iter().map(|job| {
        generator_job(job)
            .map(|generated| (job.name.clone(), generated.cache(cache.cloned())))
            .map_err(|problems| of_job_entry(&asked.config, &job.name, problems))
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
        output: job.output.clone(),
        types: job.types.clone(),
        backend: job.backend,
        layout: job.layout,
        only: job.only.clone(),
        except: job.except.clone(),
        rename: job.rename.clone(),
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

/// What `job` would write and say, or the lines of what stops it.
fn planned(job: &Job, format: Format) -> Result<Vec<Effect>, Vec<String>> {
    job.plan(module)
        .check(job.target().root())
        .map(|effects| effects.iter().filter_map(|effect| effect_of(effect, format)).collect())
        .map_err(|errors| drawn(errors, format))
}

/// The lines of the errors of the generator.
fn drawn(errors: sofi::Errors, format: Format) -> Vec<String> {
    report::rendered(errors.into_iter().map(CoreError::from), format).stderr
}

/// `effect` as data; a warning is drawn here, as the flags' path draws it.
fn effect_of(effect: &sofi::Effect, format: Format) -> Option<Effect> {
    let view =
        View { mode: Mode::Write, format, warnings: Warnings::Show, features: FeatureOutput::Skip };
    let note = |kind| Some(Effect::Note { kind, lines: report::lines(effect, view) });
    match effect {
        sofi::Effect::Write { path, old, new } => {
            Some(Effect::Write { path: path.clone(), old: old.clone(), new: new.clone() })
        }
        sofi::Effect::Remove { path, old } => {
            Some(Effect::Remove { path: path.clone(), old: old.clone() })
        }
        sofi::Effect::Warn { .. } => note(Kind::Warned),
        sofi::Effect::Keep { .. } => note(Kind::Kept),
        sofi::Effect::Features { table, .. } => Some(Effect::Features(table.to_string())),
        sofi::Effect::Input { .. } => None,
    }
}

#[cfg(test)]
mod tests {

    use sofi_core::config::{Backend, Layout};

    use super::*;

    /// A job of the library `lib` whose manifest is the `custom_elements` field.
    fn job(name: &str, lib: &str, custom_elements: &str) -> Library {
        Library {
            name: name.into(),
            dir: lib.into(),
            custom_elements: custom_elements.into(),
            output: "out.rs".into(),
            types: None,
            backend: Backend::Html,
            layout: Layout::File,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            pins: sofi_core::package::Pins::default(),
        }
    }

    fn asked(jobs: Vec<Library>) -> Asked {
        let (config, editor, format) = ("sofi.toml".into(), Editor::default(), Format::Text);
        Asked { config, jobs, editor, format }
    }

    #[test]
    fn a_manifest_field_that_leaves_the_package_is_a_problem_of_the_entry() {
        let answer = run(&asked(vec![job("a", "lib/a", "../b/cem.json")]), None);

        assert_eq!(
            answer,
            Answer::Refused(vec![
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
        let answer = run(&asked(jobs), None);

        assert_eq!(
            answer,
            Answer::Refused(vec![
                "  × the entries a and b both write out.rs".into(),
                "  help: give each entry its own output".into(),
            ])
        );
    }
}
