//! Checked file writes for placement plans.
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use sofi_types::codegen::{Error, Errors};

use crate::files::{
    bounded,
    stage::{OutputSnapshot, StagedFile},
};

/// Keeps snapshots of changed targets so staging can detect concurrent updates.
pub(crate) fn target_disk_entries(
    root: &Path,
    planned: &BTreeMap<PathBuf, String>,
) -> Result<BTreeMap<PathBuf, OutputSnapshot>, Errors> {
    let changes = crate::error::all(planned.iter().map(|(path, expected)| {
        let full = root.join(path);
        check_read(root, &full)?;
        let old =
            OutputSnapshot::capture(&full).map_err(|source| Error::Read { path: full, source })?;
        let changed =
            old == OutputSnapshot::Missing || old != OutputSnapshot::from(expected.as_bytes());
        Ok::<_, Error>(changed.then(|| (path.clone(), old)))
    }))?;
    Ok(changes.into_iter().flatten().collect())
}

fn check_read(root: &Path, path: &Path) -> Result<(), Error> {
    match link_under(root, path).map_err(|source| Error::Read { path: path.to_owned(), source })? {
        Some(link) => Err(Error::Symlink { link }),
        None => Ok(()),
    }
}

/// Stages all writes before publication and rechecks every destination at commit time.
pub(crate) fn apply<'a>(
    root: &Path,
    write: impl IntoIterator<Item = (&'a PathBuf, &'a String, OutputSnapshot)>,
) -> Result<(), Error> {
    let staged = write
        .into_iter()
        .map(|(path, text, original)| {
            stage_file_under(root, &root.join(path), text.as_bytes(), original)
        })
        .collect::<Result<Vec<_>, _>>()?;
    for file in &staged {
        place(root, file)?;
    }
    Ok(())
}

fn stage_file_under(
    root: &Path,
    path: &Path,
    bytes: &[u8],
    original: OutputSnapshot,
) -> Result<StagedFile, Error> {
    let failed = |source| Error::Write { path: path.to_path_buf(), source };
    check_write(root, path)?;
    path.parent().map(bounded::create_dir_all).unwrap_or(Ok(())).map_err(failed)?;
    StagedFile::new_if_unchanged(path, bytes, original).map_err(failed)
}

fn check_write(root: &Path, path: &Path) -> Result<(), Error> {
    match link_under(root, path).map_err(|source| Error::Write { path: path.to_owned(), source })? {
        Some(link) => Err(Error::Symlink { link }),
        None => Ok(()),
    }
}

/// The first symbolic link at `path` or at a directory of it below `root`, if
/// there is one; `root` itself may be a link.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// assert_eq!(sofi::cli_files::link_under(dir.path(), &dir.path().join("out/a.rs"))?, None);
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// The path falls outside the root, contains a parent component, or cannot be inspected.
pub fn link_under(root: &Path, path: &Path) -> std::io::Result<Option<PathBuf>> {
    let outside =
        || std::io::Error::new(ErrorKind::InvalidInput, "path is outside the output root");
    let relative = path.strip_prefix(root).map_err(|_| outside())?;
    if relative.components().any(|part| !matches!(part, Component::CurDir | Component::Normal(_))) {
        return Err(outside());
    }
    let mut candidate = root.to_path_buf();
    relative
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .find_map(|part| {
            candidate.push(part);
            match bounded::symlink_metadata(&candidate) {
                Ok(found) => found.is_symlink().then(|| Ok(candidate.clone())),
                Err(source) if source.kind() == ErrorKind::NotFound => None,
                Err(source) => Some(Err(source)),
            }
        })
        .transpose()
}

fn place(root: &Path, staged: &StagedFile) -> Result<(), Error> {
    check_write(root, staged.target())?;
    staged.commit().map_err(|source| Error::Write { path: staged.target().to_owned(), source })
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        io::ErrorKind,
        path::{Path, PathBuf},
    };

    use sofi_test_common::fixture;
    use sofi_types::codegen::Error;

    use crate::files::{
        bounded,
        stage::OutputSnapshot,
        write::{apply, place, stage_file_under, target_disk_entries},
    };

    use crate::{Codegen, maud::Elements};

    fn write_under(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        place(root, &stage_file_under(root, path, bytes, OutputSnapshot::Missing)?)
    }

    fn names(dir: &Path) -> Vec<PathBuf> {
        let entries = bounded::read_dir(dir).unwrap();
        let names = entries.map(|entry| PathBuf::from(entry.unwrap().file_name()));
        names.collect::<BTreeSet<_>>().into_iter().collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_write_leaves_the_earlier_files_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        fixture::write(dir.path().join("a.rs"), "old").unwrap();
        fixture::create_dir(dir.path().join("b.rs")).unwrap();
        let new = "new".to_owned();
        let first = PathBuf::from("a.rs");
        let second = PathBuf::from("b.rs");
        let write = [
            (&first, &new, OutputSnapshot::from("old".as_bytes())),
            (&second, &new, OutputSnapshot::Missing),
        ];
        let result = apply(dir.path(), write);
        assert_eq!(
            (
                result.is_err(),
                fixture::read_text(dir.path().join("a.rs")).unwrap(),
                names(dir.path())
            ),
            (true, "old".to_owned(), vec![PathBuf::from("a.rs"), PathBuf::from("b.rs")])
        );
    }

    #[cfg(unix)]
    #[test]
    fn linked_output_directories_are_refused_during_comparison() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::create_dir(root.join("sources")).unwrap();
        fixture::symlink(root.join("sources"), root.join("modules")).unwrap();
        let planned = BTreeMap::from([("modules/out.rs".into(), String::new())]);
        let errors = target_disk_entries(root, &planned).unwrap_err();
        assert!(matches!(errors.iter().next(), Some(Error::Symlink { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_introduced_after_staging_prevents_publication() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let modules = root.join("ui");
        let moved = root.join("moved");
        let path = modules.join("mod.rs");
        let staged = stage_file_under(root, &path, b"new", OutputSnapshot::Missing).unwrap();
        bounded::rename(&modules, &moved).unwrap();
        fixture::symlink(&moved, &modules).unwrap();
        let result = place(root, &staged);
        assert!(matches!(result, Err(Error::Symlink { .. })));
        assert_eq!(bounded::symlink_metadata(&path).unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_does_not_follow_a_redirected_parent_to_an_unrelated_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let modules = root.join("ui");
        let outside = tempfile::tempdir().unwrap();
        let path = modules.join("mod.rs");
        let staged = stage_file_under(root, &path, b"new", OutputSnapshot::Missing).unwrap();
        let unrelated = outside.path().join(&names(&modules)[0]);
        fixture::write(&unrelated, "mine").unwrap();
        bounded::rename(&modules, root.join("moved")).unwrap();
        fixture::symlink(outside.path(), &modules).unwrap();
        drop(staged);
        assert_eq!(bounded::read(unrelated).unwrap(), b"mine");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_substituted_for_a_staged_file_is_not_published_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("mod.rs");
        let staged = stage_file_under(root, &path, b"new", OutputSnapshot::Missing).unwrap();
        let temporary = root.join(&names(root)[0]);
        bounded::remove_file(&temporary).unwrap();
        fixture::symlink(root.join("other"), &temporary).unwrap();
        let err = place(root, &staged).unwrap_err();
        assert!(
            matches!(
                &err,
                Error::Write { path: err_path, source }
                    if *err_path == path && source.kind() == ErrorKind::AlreadyExists
            ),
            "{err:?}"
        );
        drop(staged);
        assert!(bounded::symlink_metadata(&temporary).unwrap().is_symlink());
        assert_eq!(bounded::symlink_metadata(path).unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn linked_rust_sources_are_refused_during_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::symlink(root.join("absent"), root.join("old.rs")).unwrap();
        let planned = BTreeMap::from([("old.rs".into(), String::new())]);
        let errors = target_disk_entries(root, &planned).unwrap_err();
        assert!(matches!(errors.iter().next(), Some(Error::Symlink { .. })));
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::directory_link(true, "pkg/run.sh", "pkg")]
    #[case::file_link(false, "run.sh", "run.sh")]
    fn symlink_under_root_is_refused_leaving_outside_untouched(
        #[case] link_dir: bool,
        #[case] write_rel: &str,
        #[case] expected_link_rel: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        let root = dir.path().join("vendor");
        bounded::create_dir_all(&outside).unwrap();
        bounded::create_dir_all(&root).unwrap();
        let outside_file = outside.join("run.sh");
        fixture::write(&outside_file, "mine").unwrap();
        let link_target = if link_dir { outside.as_path() } else { outside_file.as_path() };
        fixture::symlink(link_target, root.join(expected_link_rel)).unwrap();
        let result = write_under(&root, &root.join(write_rel), b"evil");
        assert_eq!(
            result.unwrap_err().to_string(),
            format!(
                "{} is a symbolic link; sofi does not write through it",
                root.join(expected_link_rel).display()
            )
        );
        assert_eq!(fixture::read_text(&outside_file).unwrap(), "mine");
        assert_eq!(names(&outside), [PathBuf::from("run.sh")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_a_link_is_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let root = dir.path().join("vendor");
        fixture::create_dir(&real).unwrap();
        fixture::symlink(&real, &root).unwrap();
        write_under(&root, &root.join("a/b.js"), b"new").unwrap();
        assert_eq!(fixture::read_text(real.join("a/b.js")).unwrap(), "new");
    }

    #[rstest::rstest]
    #[case::foreign("// mine")]
    #[case::generated("// Generated by sofi\n// mine")]
    fn stale_plan_preserves_edits_to_the_target(#[case] edit: &str) {
        let dir = tempfile::tempdir().unwrap();
        let modules = dir.path().join("ui");
        fixture::create_dir(&modules).unwrap();
        let name = "mod.rs";
        let path = modules.join(name);
        fixture::write(&path, "// Generated by sofi\n// orig").unwrap();
        let elements =
            Elements::from_manifest_json(include_str!("../../../../tests/fixtures/button.json"));
        let plan = Codegen::file("ui/mod.rs", elements)
            .generate_placements()
            .plan_writes(Ok(dir.path()))
            .unwrap();
        fixture::write(&path, edit).unwrap();
        let result = plan.apply();
        assert_eq!(fixture::read_text(&path).unwrap(), edit);
        assert_eq!(names(&modules), [PathBuf::from(name)]);
        assert!(matches!(result, Err(Error::Write { .. })));
    }

    #[test]
    fn writes_only_the_requested_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sibling = root.join("old.rs");
        fixture::write(&sibling, "// Generated by sofi").unwrap();
        let path = PathBuf::from("mod.rs");
        let text = "text".to_owned();
        apply(root, [(&path, &text, OutputSnapshot::Missing)]).unwrap();
        assert_eq!(fixture::read_text(root.join("mod.rs")).unwrap(), "text");
        assert_eq!(fixture::read_text(sibling).unwrap(), "// Generated by sofi");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_targets_propagate_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::create_dir(root.join("ui")).unwrap();
        let unreadable = root.join("ui/secret.rs");
        fixture::write(&unreadable, "fn secret() {}").unwrap();
        let file = bounded::open(&unreadable).unwrap();
        fixture::chmod(&file, 0o000).unwrap();

        let planned = BTreeMap::from([("ui/secret.rs".into(), String::new())]);
        let errors = target_disk_entries(root, &planned).unwrap_err();
        fixture::chmod(&file, 0o644).unwrap();

        assert!(matches!(errors.iter().next(), Some(Error::Read { .. })));
    }
}
