//! Plans file changes by comparing generated modules with the current output.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use sofi::{CodegenOutput, Error, Errors, PlacementProblem, cli_files::read_output_entries};
use sofi_core::{
    exchange::CodegenChanges,
    report::reconcile::{DiskEntry, ForeignFileConflict, ManagedOutput, ReconcileInput, reconcile},
};

use crate::generate::job::{Destination, Job};

/// What `job` would change, or every problem with it.
pub(crate) fn plan(job: &Job, mut generated: CodegenOutput) -> Result<CodegenChanges, Errors> {
    let disk = read_job_outputs(job.output(), &mut generated).map_err(Errors::from)?;
    reconcile_outputs(job, generated, &disk)
}

fn reconcile_outputs(
    job: &Job,
    generated: CodegenOutput,
    disk: &BTreeMap<PathBuf, DiskEntry>,
) -> Result<CodegenChanges, Errors> {
    let root = job.output().root();
    let outputs = managed_outputs(job.output(), &generated);
    let CodegenOutput { files, diagnostics, features, .. } = generated;
    let input = ReconcileInput { outputs: &outputs, files: &files };
    let changes = reconcile(input, disk)
        .map_err(|conflicts| conflicts.map(|conflict| reconcile_error(root, conflict)))?;
    Ok(CodegenChanges {
        root: root.to_path_buf(),
        diagnostics,
        write: changes
            .writes
            .into_iter()
            .map(|(path, diff)| (root.join(&path), (diff.old, diff.new)))
            .collect(),
        remove: changes.removes.into_iter().map(|(path, old)| (root.join(&path), old)).collect(),
        keep: changes.kept.into_iter().map(|path| root.join(path)).collect(),
        features,
    })
}

fn managed_outputs(output: &Destination, generated: &CodegenOutput) -> Vec<ManagedOutput> {
    match output {
        Destination::ModuleDir { dir, .. } => vec![ManagedOutput::ModuleDir(dir.clone())],
        Destination::File { .. } | Destination::FilePerManifest { .. } => {
            generated.files.keys().cloned().map(ManagedOutput::SingleFile).collect()
        }
    }
}

fn reconcile_error(root: &Path, conflict: ForeignFileConflict) -> Error {
    Error::Placement {
        path: match conflict.output {
            ManagedOutput::SingleFile(path) | ManagedOutput::ModuleDir(path) => path,
        },
        problem: PlacementProblem::NotGenerated(root.join(conflict.path)),
    }
}

fn read_job_outputs(
    output: &Destination,
    generated: &mut CodegenOutput,
) -> Result<BTreeMap<PathBuf, DiskEntry>, Error> {
    let module_dir = match output {
        Destination::ModuleDir { dir, .. } => Some(dir.as_path()),
        Destination::File { .. } | Destination::FilePerManifest { .. } => None,
    };
    read_output_entries(output.root(), module_dir, &mut generated.files)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::PathBuf,
    };

    use rstest::rstest;
    use sofi::CodegenOutput;
    use sofi_core::{
        codegen::{self, CodegenSettings, Layout},
        report::reconcile::{DiskEntry, GENERATED_HEADER},
    };

    use crate::generate::{
        changes::{read_job_outputs, reconcile_outputs},
        job::{self, Job},
    };

    fn generated_output(file: &str) -> CodegenOutput {
        CodegenOutput {
            files: BTreeMap::from([(PathBuf::from(file), "new".to_owned())]),
            ..CodegenOutput::default()
        }
    }

    fn job(output: &str, layout: Layout) -> Job {
        Job::prepare(
            job::Inputs {
                manifests: PathBuf::from("a.json").into(),
                settings: CodegenSettings {
                    output: output.into(),
                    types: None,
                    backend: codegen::Backend::Html,
                    loader: codegen::Loader::ImportMap,
                    layout,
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
                pins: None,
            },
            |_| "a".to_owned(),
        )
        .unwrap()
    }

    #[test]
    fn diffs_include_all_old_text_but_skip_identical_files_and_preserve_foreign_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let modules = dir.path().join("ui");
        std::fs::create_dir(&modules).unwrap();
        let job = job(modules.to_str().unwrap(), Layout::Modules);
        let old = format!("{GENERATED_HEADER} {}", "é".repeat(8192));
        let new = format!("{old}!");
        std::fs::write(modules.join("mod.rs"), &old).unwrap();
        std::fs::write(modules.join("same.rs"), &old).unwrap();
        std::fs::write(modules.join("gone.rs"), &old).unwrap();
        std::fs::write(modules.join("mine.rs"), "fn mine() {}").unwrap();
        let mut output = CodegenOutput {
            files: BTreeMap::from([
                (PathBuf::from("ui/mod.rs"), new.clone()),
                (PathBuf::from("ui/same.rs"), old.clone()),
            ]),
            ..CodegenOutput::default()
        };
        let disk = read_job_outputs(job.output(), &mut output).unwrap();
        let changes = reconcile_outputs(&job, output, &disk).unwrap();
        assert_eq!(
            changes.write,
            BTreeMap::from([(modules.join("mod.rs"), (Some(old.clone()), new))])
        );
        assert_eq!(changes.remove, BTreeMap::from([(modules.join("gone.rs"), old)]));
        assert_eq!(changes.keep, BTreeSet::from([modules.join("mine.rs")]));
    }

    #[rstest]
    #[case::hand_written(Some(DiskEntry::Utf8("// mine".to_owned())), true)]
    #[case::non_utf8(Some(DiskEntry::NonUtf8), true)]
    #[case::generated(
        Some(DiskEntry::Utf8("// Generated by sofi from a.json. Do not edit.\n".to_owned())),
        false
    )]
    #[case::absent(None, false)]
    fn only_a_file_without_the_header_is_foreign(
        #[case] on_disk: Option<DiskEntry>,
        #[case] is_foreign: bool,
    ) {
        let disk: BTreeMap<PathBuf, DiskEntry> =
            on_disk.map(|entry| (PathBuf::from("a.rs"), entry)).into_iter().collect();
        let result =
            reconcile_outputs(&job("out/a.rs", Layout::File), generated_output("a.rs"), &disk);
        assert_eq!(result.err().is_some(), is_foreign);
    }

    #[rstest]
    #[case::file("out/a.rs", Layout::File, "a.rs", "a.rs")]
    #[case::each("out", Layout::File, "a.rs", "a.rs")]
    #[case::modules("out/gen", Layout::Modules, "gen/button.rs", "gen")]
    #[case::features("out/gen", Layout::Features, "gen/button.rs", "gen")]
    fn the_error_names_the_placement_of_the_file(
        #[case] output: &str,
        #[case] layout: Layout,
        #[case] file: &str,
        #[case] placement: &str,
    ) {
        let disk = BTreeMap::from([(PathBuf::from(file), DiskEntry::Utf8("// mine".to_owned()))]);

        let errors: Vec<_> = reconcile_outputs(&job(output, layout), generated_output(file), &disk)
            .unwrap_err()
            .into_iter()
            .map(|error| (error.diagnostic_code(), error.to_string()))
            .collect();

        assert_eq!(errors, [("SOFI0518", format!("cannot place {placement:?}"))]);
    }
}
