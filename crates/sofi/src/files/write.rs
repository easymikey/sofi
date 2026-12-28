//! File writes and stale output checks for placement plans.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use sofi_types::{
    codegen::Error,
    reconcile::{DiskEntry, GENERATED_HEADER},
};

use crate::files::{
    bounded,
    output::{self, OutputStatus},
    stage::{OutputSnapshot, StagedFile},
};

pub(crate) type Target = OutputStatus<OutputSnapshot>;

/// Compares managed outputs without retaining their previous text or open handles.
///
/// # Errors
///
/// Returns an error if a path crosses a symbolic link below `root`, a directory cannot be
/// listed, or an existing file cannot be read.
pub(crate) fn target_disk_entries<'a>(
    root: &Path,
    dirs: impl IntoIterator<Item = &'a Path>,
    planned: &BTreeMap<PathBuf, String>,
) -> Result<BTreeMap<PathBuf, Target>, Error> {
    compare_outputs(root, dirs, planned, output::snapshot_output)
}

/// Returns the previous text for CLI diffs, pruning identical files from `planned`.
/// Foreign files are represented by a marker, never the user's text.
///
/// # Errors
/// Returns an error if an output crosses a symlink below `root` or cannot be read.
///
/// # Examples
/// ```
/// let root = tempfile::tempdir()?;
/// let disk = sofi::cli_files::read_output_entries(root.path(), None, &mut Default::default())?;
/// assert!(disk.is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn read_output_entries(
    root: &Path,
    module_dir: Option<&Path>,
    planned: &mut BTreeMap<PathBuf, String>,
) -> Result<BTreeMap<PathBuf, DiskEntry>, Error> {
    let entries = compare_outputs(root, module_dir, planned, |full, header, expected| {
        output::compare_output(full, header, expected, std::io::read_to_string)
    })?;
    Ok(entries
        .into_iter()
        .filter_map(|(path, status)| match status {
            OutputStatus::Missing => None,
            OutputStatus::Unchanged => {
                planned.remove(&path);
                None
            }
            OutputStatus::Foreign => Some((path, DiskEntry::NonUtf8)),
            OutputStatus::Changed(old) => Some((path, DiskEntry::Utf8(old))),
        })
        .collect())
}

fn compare_outputs<'a, T>(
    root: &Path,
    dirs: impl IntoIterator<Item = &'a Path>,
    planned: &BTreeMap<PathBuf, String>,
    compare: fn(&Path, &str, Option<&str>) -> std::io::Result<OutputStatus<T>>,
) -> Result<BTreeMap<PathBuf, OutputStatus<T>>, Error> {
    let listed = dirs
        .into_iter()
        .map(|dir| list_rs(root, dir, planned))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten();
    let paths: BTreeSet<PathBuf> = listed.chain(planned.keys().cloned()).collect();
    paths
        .into_iter()
        .map(|path| {
            let full = root.join(&path);
            check_read(root, &full)?;
            let expected = planned.get(&path).map(String::as_str);
            let status = compare(&full, GENERATED_HEADER, expected)
                .map_err(|source| Error::Read { path: full, source })?;
            Ok((path, status))
        })
        .collect()
}

fn check_read(root: &Path, path: &Path) -> Result<(), Error> {
    match link_under(root, path).map_err(|source| Error::Read { path: path.to_owned(), source })? {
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
    output::module_siblings(root, dir, planned).map_err(|source| Error::Read { path: full, source })
}

/// Checks removals and stages all writes before publishing any file. Rechecks each
/// destination before replacing or removing it; late failures do not roll back prior files.
pub(crate) fn apply<'a>(
    root: &Path,
    write: impl IntoIterator<Item = (&'a PathBuf, &'a String, OutputSnapshot)>,
    remove: &BTreeMap<PathBuf, OutputSnapshot>,
) -> Result<(), Error> {
    for (path, original) in remove {
        check_remove(root, &root.join(path), *original)?;
    }
    let (module_roots, other_files): (Vec<_>, Vec<_>) = write
        .into_iter()
        .map(|(path, text, original)| {
            stage_file_under(root, &root.join(path), text.as_bytes(), original)
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .partition(|staged| staged.target().file_name().is_some_and(|name| name == "mod.rs"));
    for staged in other_files.into_iter().chain(module_roots) {
        place(root, &staged)?;
    }
    for (path, original) in remove {
        let full = root.join(path);
        check_remove(root, &full, *original)?;
        bounded::remove_file(&full).map_err(|source| Error::Write { path: full, source })?;
    }
    Ok(())
}

fn check_remove(root: &Path, path: &Path, original: OutputSnapshot) -> Result<(), Error> {
    check_write(root, path)?;
    original.verify(path).map_err(|source| Error::Write { path: path.to_owned(), source })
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
/// assert_eq!(sofi::link_under(dir.path(), &dir.path().join("out/a.rs"))?, None);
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

    #[cfg(all(feature = "pretty", feature = "maud"))]
    use sofi_codegen::engine::Link;
    use sofi_test_common::fixture;
    use sofi_types::codegen::Error;

    use crate::files::{
        bounded,
        stage::OutputSnapshot,
        write::{Target, apply, place, stage_file_under, target_disk_entries},
    };
    #[cfg(all(feature = "pretty", feature = "maud"))]
    use crate::{
        maud::Elements,
        plan::placement::{Codegen, HeaderFormat},
    };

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
        let result = apply(dir.path(), write, &BTreeMap::new());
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
    fn linked_module_paths_are_refused_during_discovery_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::create_dir(root.join("sources")).unwrap();
        fixture::symlink(root.join("sources"), root.join("modules")).unwrap();
        let list = target_disk_entries(root, [Path::new("modules")], &BTreeMap::new());
        let stale =
            BTreeMap::from([("modules/old.rs".into(), OutputSnapshot::from("old".as_bytes()))]);
        let remove = apply(root, [], &stale);
        assert!(matches!(list, Err(Error::Symlink { .. })));
        assert!(matches!(remove, Err(Error::Symlink { .. })));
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
        let listed = target_disk_entries(root, [Path::new("")], &BTreeMap::new());
        let planned =
            target_disk_entries(root, [], &BTreeMap::from([("old.rs".into(), String::new())]));
        assert!(matches!(listed, Err(Error::Symlink { .. })));
        assert!(matches!(planned, Err(Error::Symlink { .. })));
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

    #[test]
    fn non_utf8_files_are_preserved_as_foreign_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::create_dir(root.join("ui")).unwrap();
        fixture::write(root.join("ui/binary.rs"), [0xff, 0xfe]).unwrap();
        fixture::write(root.join("planned.rs"), [0xff]).unwrap();
        fixture::write(root.join("ok.rs"), "text").unwrap();

        let entries = target_disk_entries(
            root,
            [Path::new("ui")],
            &BTreeMap::from([
                ("planned.rs".into(), String::new()),
                ("ok.rs".into(), "text".into()),
            ]),
        )
        .unwrap();
        assert_eq!(
            entries,
            BTreeMap::from([
                (PathBuf::from("ok.rs"), Target::Foreign),
                (PathBuf::from("planned.rs"), Target::Foreign),
                (PathBuf::from("ui/binary.rs"), Target::Foreign),
            ])
        );
    }

    #[cfg(all(feature = "pretty", feature = "maud"))]
    #[rstest::rstest]
    #[case::write("mod.rs", "// mine")]
    #[case::remove("obsolete.rs", "// Generated by sofi\n// mine")]
    fn stale_plan_preserves_edits_to_modules(#[case] name: &str, #[case] edit: &str) {
        let dir = tempfile::tempdir().unwrap();
        let modules = dir.path().join("ui");
        fixture::create_dir(&modules).unwrap();
        let path = modules.join(name);
        fixture::write(&path, "// Generated by sofi\n// orig").unwrap();
        let elements =
            Elements::from_manifest_json(include_str!("../../../../tests/fixtures/button.json"));
        let plan = Codegen::modules("ui", elements)
            .generate_placements(HeaderFormat::Included, |_| Link::Mod)
            .plan_writes(Ok(dir.path()))
            .unwrap();
        fixture::write(&path, edit).unwrap();
        let result = plan.apply();
        assert_eq!(fixture::read_text(&path).unwrap(), edit);
        assert_eq!(names(&modules), [PathBuf::from(name)]);
        assert!(matches!(result, Err(Error::Write { .. })));
    }

    #[test]
    fn apply_writes_new_paths_and_removes_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let stale = root.join("old.rs");
        fixture::write(&stale, "old").unwrap();
        let path = PathBuf::from("out/a.rs");
        let text = "text".to_owned();
        let remove = BTreeMap::from([("old.rs".into(), OutputSnapshot::from("old".as_bytes()))]);
        apply(root, [(&path, &text, OutputSnapshot::Missing)], &remove).unwrap();
        assert_eq!(fixture::read_text(root.join("out/a.rs")).unwrap(), "text");
        assert_eq!(bounded::symlink_metadata(&stale).unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_files_in_module_dirs_propagate_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::create_dir(root.join("ui")).unwrap();
        let unreadable = root.join("ui/secret.rs");
        fixture::write(&unreadable, "fn secret() {}").unwrap();
        let file = bounded::open(&unreadable).unwrap();
        fixture::chmod(&file, 0o000).unwrap();

        let entries_err = target_disk_entries(root, [Path::new("ui")], &BTreeMap::new());
        fixture::chmod(&file, 0o644).unwrap();

        assert!(matches!(entries_err, Err(Error::Read { .. })));
    }
}
