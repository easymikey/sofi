//! What the plan of a job would change under its target: the output of the
//! generator against the files that are there. Reads, never writes.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi::{
    __private::GENERATED_HEADER, CodegenOutput, Error, Errors, PlacementProblem, Reconciled,
    reconcile,
};
use sofi_core::exchange::CodegenChanges;

use super::{job::Job, module};

/// What `job` would change, or every problem with it.
pub(crate) fn of(job: &Job) -> Result<CodegenChanges, Errors> {
    let root = job.target().root();
    let want = job.plan(module).output()?;
    let disk = on_disk(root, &want).map_err(Errors::from)?;
    let foreign = not_generated(job, &want, &disk);
    foreign.into_iter().map(Errors::from).reduce(Errors::combine).map(Err).unwrap_or(Ok(()))?;
    let Reconciled { write, remove, keep } = reconcile(&want, &disk);
    Ok(CodegenChanges {
        root: root.to_path_buf(),
        diagnostics: want.diagnostics,
        write: write
            .into_iter()
            .map(|(path, new)| (root.join(&path), (disk.get(&path).cloned(), new)))
            .collect(),
        remove: remove
            .into_iter()
            .map(|path| (root.join(&path), disk.get(&path).cloned().unwrap_or_default()))
            .collect(),
        keep: keep.into_iter().map(|path| root.join(path)).collect(),
        features: want.features,
    })
}

/// Writes the files, creating directories, and removes the stale ones.
pub(crate) fn apply(changes: &CodegenChanges) -> Result<(), Error> {
    changes.write.iter().try_for_each(|(path, (_, new))| {
        sofi::__private::write_under(&changes.root, path, new.as_bytes())
    })?;
    changes.remove.keys().try_for_each(|path| {
        std::fs::remove_file(path).map_err(|source| Error::Write { path: path.clone(), source })
    })
}

/// An error for every wanted file that exists without the generated header,
/// which nothing overwrites.
fn not_generated(job: &Job, want: &CodegenOutput, disk: &BTreeMap<PathBuf, String>) -> Vec<Error> {
    let root = job.target().root();
    want.files
        .keys()
        .filter(|path| disk.get(*path).is_some_and(|old| !old.starts_with(GENERATED_HEADER)))
        .map(|path| Error::Placement {
            path: job.target().placement_of(path),
            problem: PlacementProblem::NotGenerated(root.join(path)),
        })
        .collect()
}

/// What `root` holds at the wanted files and at every `.rs` file of a module
/// directory, by path under `root`; a file that is not there does not exist.
fn on_disk(root: &Path, want: &CodegenOutput) -> Result<BTreeMap<PathBuf, String>, Error> {
    let dirs: BTreeSet<&Path> = want
        .files
        .keys()
        .filter(|path| path.file_name().is_some_and(|name| name == "mod.rs"))
        .filter_map(|path| path.parent())
        .collect();
    let listed = dirs
        .into_iter()
        .map(|dir| rs_files(root, dir))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .map(|path| {
            let text = std::fs::read_to_string(root.join(&path)).unwrap_or_default();
            (path, text)
        });
    let planned = want
        .files
        .keys()
        .map(|path| Ok((path, read_existing(&root.join(path))?)))
        .collect::<Result<Vec<_>, Error>>()?
        .into_iter()
        .filter_map(|(path, text)| Some((path.clone(), text?)));
    Ok(listed.chain(planned).collect())
}

/// The `.rs` files directly in `dir` under `root`, by path under `root`; none
/// when it does not exist.
fn rs_files(root: &Path, dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let read = |source| Error::Read { path: root.join(dir), source };
    match std::fs::read_dir(root.join(dir)) {
        Ok(entries) => entries
            .map(|entry| Ok(dir.join(entry?.file_name())))
            .collect::<Result<Vec<_>, std::io::Error>>(),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(source),
    }
    .map(|paths| {
        paths.into_iter().filter(|path| path.extension().is_some_and(|ext| ext == "rs")).collect()
    })
    .map_err(read)
}

/// The text of `path`, or `None` when it does not exist.
fn read_existing(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read { path: path.to_path_buf(), source }),
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{
        super::job::{CodegenSettings, Entry, Layout, codegen},
        *,
    };

    fn wanted() -> CodegenOutput {
        CodegenOutput {
            files: BTreeMap::from([(PathBuf::from("a.rs"), "new".to_owned())]),
            ..CodegenOutput::default()
        }
    }

    fn job(output: &str, layout: Layout) -> Job {
        Job::try_from(Entry {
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
            },
            pins: None,
        })
        .unwrap()
    }

    #[rstest]
    #[case::hand_written(Some("// mine"), 1)]
    #[case::generated(Some("// Generated by sofi from a.json. Do not edit.\n"), 0)]
    #[case::absent(None, 0)]
    fn only_a_file_without_the_header_is_foreign(
        #[case] on_disk: Option<&str>,
        #[case] foreign: usize,
    ) {
        let disk: BTreeMap<PathBuf, String> =
            on_disk.map(|text| (PathBuf::from("a.rs"), text.to_owned())).into_iter().collect();
        assert_eq!(not_generated(&job("out/a.rs", Layout::File), &wanted(), &disk).len(), foreign);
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
        let want = CodegenOutput {
            files: BTreeMap::from([(PathBuf::from(file), "new".to_owned())]),
            ..CodegenOutput::default()
        };
        let disk = BTreeMap::from([(PathBuf::from(file), "// mine".to_owned())]);

        let errors: Vec<String> = not_generated(&job(output, layout), &want, &disk)
            .iter()
            .map(ToString::to_string)
            .collect();

        assert_eq!(errors, [format!("cannot place {placement:?}")]);
    }
}
