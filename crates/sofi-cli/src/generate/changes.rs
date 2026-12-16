//! Plans file changes by comparing generated modules with the current output.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi::{CodegenOutput, Error, Errors, PlacementProblem, custom_data::CustomDataElement};
use sofi_core::{
    exchange::{CodegenChanges, CustomDataOutputs},
    report::reconcile::{
        DiskEntry, FeatureTable, GENERATED_HEADER, ManagedOutput, ModuleGating, ReconcileConflict,
        ReconcileInput, reconcile,
    },
    validated::NonEmptyVec,
};

use super::job::{DirectoryLayout, Job, JobOutput};

/// What `job` would change, or every problem with it.
pub(crate) fn plan(
    job: &Job,
    custom_data: &CustomDataOutputs,
) -> Result<(CodegenChanges, Vec<CustomDataElement>), Errors> {
    let plan = job.plan();
    let (mut generated, elements) = if custom_data.html.is_none() && custom_data.css.is_none() {
        (plan.output()?, Vec::new())
    } else {
        let (output, data) = plan.output_with_custom_data()?;
        (output, data.0)
    };
    let disk = target_disk_entries(job.output(), &mut generated).map_err(Errors::from)?;
    Ok((reconcile_job(job, generated, &disk)?, elements))
}

fn reconcile_job(
    job: &Job,
    generated: CodegenOutput,
    disk: &BTreeMap<PathBuf, DiskEntry>,
) -> Result<CodegenChanges, Errors> {
    let root = job.output().root();
    let scopes = job_scopes(job.output(), &generated);
    let CodegenOutput { files, diagnostics, features, .. } = generated;
    let input = ReconcileInput { scopes, files, features: FeatureTable::new() };
    let plan = reconcile(&input, disk).map_err(|conflicts| combine_conflicts(root, conflicts))?;
    Ok(CodegenChanges {
        root: root.to_path_buf(),
        diagnostics,
        write: plan
            .writes
            .into_iter()
            .map(|(path, diff)| (root.join(&path), (diff.old, diff.new)))
            .collect(),
        remove: plan.removes.into_iter().map(|(path, old)| (root.join(&path), old)).collect(),
        keep: plan.kept.into_iter().map(|path| root.join(path)).collect(),
        features,
    })
}

fn combine_conflicts(root: &Path, conflicts: NonEmptyVec<ReconcileConflict>) -> Errors {
    let (head, tail) = conflicts.into_parts();
    let first = Errors::from(reconcile_error(root, head));
    tail.into_iter()
        .map(|conflict| reconcile_error(root, conflict))
        .map(Errors::from)
        .fold(first, Errors::combine)
}

fn job_scopes(output: &JobOutput, generated: &CodegenOutput) -> Vec<ManagedOutput> {
    match output {
        JobOutput::ModuleDir { dir, layout, .. } => {
            let gating = match layout {
                DirectoryLayout::Modules => ModuleGating::Plain,
                DirectoryLayout::Features => ModuleGating::Features,
            };
            vec![ManagedOutput::ModuleDir { dir: dir.clone(), gating }]
        }
        JobOutput::File { .. } | JobOutput::FilePerManifest { .. } => {
            generated.files.keys().cloned().map(ManagedOutput::SingleFile).collect()
        }
    }
}

fn reconcile_error(root: &Path, conflict: ReconcileConflict) -> Error {
    match conflict {
        ReconcileConflict::ForeignFile { scope, path } => {
            let placement = match scope {
                ManagedOutput::SingleFile(file) => file,
                ManagedOutput::ModuleDir { dir, .. } => dir,
            };
            Error::Placement {
                path: placement,
                problem: PlacementProblem::NotGenerated(root.join(path)),
            }
        }
        ReconcileConflict::Feature(conflict) => Error::Write {
            path: PathBuf::from("Cargo.toml"),
            source: std::io::Error::other(conflict),
        },
    }
}

/// Omits identical outputs from both sides of reconciliation. Only changed
/// and stale generated files need their previous contents for CLI diffs.
fn target_disk_entries(
    output: &JobOutput,
    generated: &mut CodegenOutput,
) -> Result<BTreeMap<PathBuf, DiskEntry>, Error> {
    let root = output.root();
    let owned_dir = match output {
        JobOutput::ModuleDir { dir, .. } => Some(dir.as_path()),
        JobOutput::File { .. } | JobOutput::FilePerManifest { .. } => None,
    };
    let listed = owned_dir
        .map(|dir| list_rs(root, dir, &generated.files))
        .transpose()?
        .into_iter()
        .flatten();
    let paths: BTreeSet<PathBuf> = listed.chain(generated.files.keys().cloned()).collect();
    paths
        .into_iter()
        .map(|path| read_checked_entry(root, path, generated))
        .filter_map(Result::transpose)
        .collect()
}

fn read_checked_entry(
    root: &Path,
    path: PathBuf,
    generated: &mut CodegenOutput,
) -> Result<Option<(PathBuf, DiskEntry)>, Error> {
    use sofi_io::OutputStatus;
    let full = root.join(&path);
    check_read(root, &full)?;
    let failed = |source| Error::Read { path: full.clone(), source };
    let expected = generated.files.get(&path).map(String::as_str);
    let entry =
        match sofi_io::compare_output(&full, GENERATED_HEADER, expected, std::io::read_to_string)
            .map_err(failed)?
        {
            OutputStatus::Missing => return Ok(None),
            OutputStatus::Unchanged => {
                generated.files.remove(&path);
                return Ok(None);
            }
            // Reconciliation needs only a foreign marker, never the user's text.
            OutputStatus::Foreign => DiskEntry::NonUtf8,
            OutputStatus::Changed(old) => DiskEntry::Utf8(old),
        };
    Ok(Some((path, entry)))
}

fn check_read(root: &Path, path: &Path) -> Result<(), Error> {
    match crate::link_under_io(root, path)
        .map_err(|source| Error::Read { path: path.to_owned(), source })?
    {
        Some(link) => Err(Error::Symlink { link }),
        None => Ok(()),
    }
}

fn list_rs(
    root: &Path,
    dir: &Path,
    planned: &BTreeMap<PathBuf, String>,
) -> Result<Vec<PathBuf>, Error> {
    let full = root.join(dir);
    check_read(root, &full)?;
    sofi_io::module_siblings(root, dir, planned)
        .map_err(|source| Error::Read { path: full, source })
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{
        super::job::{CodegenSettings, JobInputs, Layout, codegen},
        *,
    };

    fn generated_output(file: &str) -> CodegenOutput {
        CodegenOutput {
            files: BTreeMap::from([(PathBuf::from(file), "new".to_owned())]),
            ..CodegenOutput::default()
        }
    }

    fn job(output: &str, layout: Layout) -> Job {
        Job::prepare(
            JobInputs {
                manifests: vec!["a.json".into()],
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
        let disk = target_disk_entries(job.output(), &mut output).unwrap();
        let changes = reconcile_job(&job, output, &disk).unwrap();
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
        let result = reconcile_job(&job("out/a.rs", Layout::File), generated_output("a.rs"), &disk);
        assert_eq!(result.err().is_some(), is_foreign);
    }

    #[rstest]
    #[case::file("out/a.rs", Layout::File, "a.rs", "a.rs")]
    #[case::each("out", Layout::File, "a.rs", "a.rs")]
    #[case::modules("out/gen", Layout::Modules, "gen/button.rs", "gen")]
    fn the_error_names_the_placement_of_the_file(
        #[case] output: &str,
        #[case] layout: Layout,
        #[case] file: &str,
        #[case] placement: &str,
    ) {
        let disk = BTreeMap::from([(PathBuf::from(file), DiskEntry::Utf8("// mine".to_owned()))]);

        let errors: Vec<String> =
            reconcile_job(&job(output, layout), generated_output(file), &disk)
                .unwrap_err()
                .into_iter()
                .map(|error| error.to_string())
                .collect();

        assert_eq!(errors, [format!("cannot place {placement:?}")]);
    }
}
