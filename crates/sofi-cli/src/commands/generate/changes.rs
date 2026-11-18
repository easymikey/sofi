//! What the plan of a job would change under its target: the output of the
//! generator against the files that are there. Reads, never writes.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi::{CodegenOutput, Diagnostic, Error, GENERATED_HEADER, PlacementProblem, reconcile};
use sofi_core::exchange::CodegenChanges;

use super::{job::Job, module, write_file};

/// What `job` would change, or every problem with it.
pub(crate) fn of(job: &Job) -> Result<CodegenChanges, Vec<Error>> {
    let root = job.target().root();
    let want =
        job.plan(module).output().map_err(|errors| errors.into_iter().collect::<Vec<_>>())?;
    let disk = on_disk(root, &want).map_err(|error| vec![error])?;
    let foreign = not_generated(root, &want, &disk);
    (!foreign.is_empty()).then_some(foreign).map(Err).unwrap_or(Ok(()))?;
    let (write, remove, kept) = reconcile(&want, &disk);
    Ok(CodegenChanges {
        warnings: warnings(job, &want),
        write: write
            .into_iter()
            .map(|(path, new)| (root.join(&path), (disk.get(&path).cloned(), new)))
            .collect(),
        remove: remove
            .into_iter()
            .map(|path| (root.join(&path), disk.get(&path).cloned().unwrap_or_default()))
            .collect(),
        kept: kept.into_iter().map(|path| root.join(path)).collect(),
        features: want.features,
    })
}

/// Writes the files, creating directories, and removes the stale ones.
pub(crate) fn apply(changes: &CodegenChanges) -> Result<(), Error> {
    changes.write.iter().try_for_each(|(path, (_, new))| write_file(path, new))?;
    changes.remove.keys().try_for_each(|path| {
        std::fs::remove_file(path).map_err(|source| Error::Write { path: path.clone(), source })
    })
}

/// The diagnostics of `want`, each with the manifest it is about: a job with
/// several manifests is generated once more per manifest to tell them apart.
fn warnings(job: &Job, want: &CodegenOutput) -> Vec<(PathBuf, Diagnostic)> {
    match job.manifests() {
        [manifest] => {
            want.warnings.iter().map(|diagnostic| (manifest.clone(), diagnostic.clone())).collect()
        }
        manifests => manifests.iter().flat_map(|manifest| warnings_of(job, manifest)).collect(),
    }
}

/// The diagnostics of generating `manifest` alone, each with it.
fn warnings_of(job: &Job, manifest: &Path) -> Vec<(PathBuf, Diagnostic)> {
    job.plan_of(manifest, &module)
        .output()
        .into_iter()
        .flat_map(|output| output.warnings)
        .map(|diagnostic| (manifest.to_path_buf(), diagnostic))
        .collect()
}

/// An error for every wanted file that exists without the generated header,
/// which nothing overwrites.
fn not_generated(
    root: &Path,
    want: &CodegenOutput,
    disk: &BTreeMap<PathBuf, String>,
) -> Vec<Error> {
    want.files
        .keys()
        .filter(|path| disk.get(*path).is_some_and(|old| !old.starts_with(GENERATED_HEADER)))
        .map(|path| Error::Placement {
            path: path.clone(),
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

    use super::*;

    fn wanted() -> CodegenOutput {
        CodegenOutput {
            files: BTreeMap::from([(PathBuf::from("a.rs"), "new".to_owned())]),
            ..CodegenOutput::default()
        }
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
        assert_eq!(not_generated(Path::new("out"), &wanted(), &disk).len(), foreign);
    }
}
