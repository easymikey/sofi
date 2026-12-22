#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{collections::BTreeMap, fs, io::ErrorKind};

#[cfg(unix)]
use sofi_core::report::FileRole;
use sofi_core::{
    event::Event,
    exchange::{CodegenChanges, CodegenResponse, RunOptions},
    file,
    report::{Expected, FileChanges, Format, WritePolicy},
};

use crate::shell::{commit, filesystem};

#[cfg(unix)]
#[test]
fn a_vendored_file_behind_a_link_is_refused_and_the_outside_file_is_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let (outside, vendor) = (dir.path().join(".bashrc"), dir.path().join("vendor"));
    let path = vendor.join("@evil/x@1.0.0/run.sh");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&outside, "mine").unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    let changes = FileChanges::new().with_write(
        path.clone(),
        b"evil".to_vec(),
        WritePolicy::generated(Some(vendor), Some(0o755), FileRole::Ordinary),
    );
    let result = commit::apply(changes, &BTreeMap::new(), drop);
    assert_eq!(result, Err(file::Error::Symlink { link: path }));
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
}

#[cfg(unix)]
#[test]
fn generated_writes_preserve_an_unreadable_destination() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("editor.json");
    fs::write(&path, "original").unwrap();
    filesystem::chmod(&path, 0).unwrap();
    let changes = FileChanges::new().with_generated_write(
        path.clone(),
        b"new".to_vec(),
        Some(dir.path().to_owned()),
    );
    let result = commit::apply(changes, &BTreeMap::new(), drop);
    filesystem::chmod(&path, 0o600).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert!(matches!(result, Err(file::Error::Read { path: failed, .. }) if failed == path));
}

#[cfg(unix)]
#[test]
fn generated_bytes_keep_permissions_but_an_explicit_mode_applies_even_to_identical_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.js");
    fs::write(&path, "old").unwrap();
    filesystem::chmod(&path, 0o600).unwrap();
    let update = || FileChanges::new().with_generated_write(path.clone(), b"new".to_vec(), None);
    commit::apply(update(), &BTreeMap::new(), drop).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o600);
    commit::apply(update(), &BTreeMap::new(), |event| panic!("unexpected: {event}")).unwrap();

    let changes = FileChanges::new().with_write(
        path.clone(),
        b"new".to_vec(),
        WritePolicy::generated(None, Some(0o755), FileRole::Ordinary),
    );
    commit::apply(changes, &BTreeMap::new(), drop).unwrap();
    assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o7777, 0o755);
}

#[test]
fn preflight_reports_the_first_invalid_path_before_staging_or_later_read_errors() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("a_out");
    let target = dir.path().join("b_dir");
    fs::create_dir(&target).unwrap();
    let changes = FileChanges::new()
        .with_generated_write(parent.join("btn.rs"), b"new".to_vec(), None)
        .with_generated_write(target.clone(), b"new".to_vec(), None)
        .with_project_edit(dir.path().join("sofi.toml"), b"cfg".to_vec(), Expected::OriginalRead);
    let result = commit::apply(changes, &BTreeMap::new(), drop);
    assert_eq!(
        result,
        Err(file::Error::Write { path: target, cause: ErrorKind::IsADirectory.into() })
    );
    assert_eq!(fs::symlink_metadata(parent).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn staging_failure_rolls_back_earlier_generated_writes_without_leaving_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("a_out/ui.rs");
    let blocker = dir.path().join("z_blocker");
    fs::write(&blocker, "not a dir").unwrap();
    let bad_target = blocker.join("nested/editor.json");
    let config = dir.path().join("sofi.toml");
    let originals = BTreeMap::from([(config.clone(), filesystem::read_file(&config))]);
    let changes = FileChanges::new()
        .with_project_edit(config.clone(), b"planned".to_vec(), Expected::OriginalRead)
        .with_generated_write(first.clone(), b"new".to_vec(), Some(dir.path().to_owned()))
        // Omit guard_root on the second target so pre-validation passes and staging hits ENOTDIR.
        .with_generated_write(bad_target.clone(), b"{}".to_vec(), None);
    let err = commit::apply(changes, &originals, drop).unwrap_err();
    assert_eq!(filesystem::read_file(&config), Ok(file::File::Missing { path: config }));
    assert!(matches!(err, file::Error::Write { path, .. } if path == bad_target));
    assert_eq!(fs::symlink_metadata(&first).unwrap_err().kind(), ErrorKind::NotFound);
    let out_entries: Vec<_> =
        fs::read_dir(dir.path().join("a_out")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(out_entries.is_empty(), "{out_entries:?}");
}

#[test]
fn publication_orders_project_edits_outputs_module_roots_and_removals() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("sofi.toml");
    let npmrc = dir.path().join(".npmrc");
    let first = dir.path().join("gen/btn.rs");
    let last = dir.path().join("gen/table.rs");
    let module = dir.path().join("gen/mod.rs");
    let obsolete = dir.path().join("a_old.rs");
    fs::write(&obsolete, "old").unwrap();
    let originals = [&config, &npmrc]
        .into_iter()
        .map(|path| (path.clone(), filesystem::read_file(path)))
        .collect();
    let changes = FileChanges::new()
        .with_write(
            npmrc.clone(),
            b"rc".to_vec(),
            WritePolicy::guarded_project(Expected::OriginalRead, 1),
        )
        .with_project_edit(config.clone(), b"cfg".to_vec(), Expected::OriginalRead)
        .with_generated_write(module.clone(), b"mod btn; mod table;".to_vec(), None)
        .with_generated_write(last.clone(), b"struct Table;".to_vec(), None)
        .with_generated_write(first.clone(), b"struct Btn;".to_vec(), None)
        .with_generated_remove(obsolete.clone(), dir.path().to_owned());
    let mut expected = [config, npmrc, first, last, module].into_iter();
    commit::apply(changes, &originals, |event| {
        let path = expected.next().unwrap();
        assert!(path.is_file());
        assert_eq!(event, Event::Wrote(path));
        assert_eq!(fs::read(&obsolete).unwrap(), b"old");
    })
    .unwrap();
    assert_eq!(expected.next(), None);
    assert_eq!(fs::symlink_metadata(obsolete).unwrap_err().kind(), ErrorKind::NotFound);
}

fn reconciled(job: CodegenChanges) -> FileChanges {
    let run = RunOptions { check: false, features: false, format: Format::Text };
    run.report_response(CodegenResponse {
        jobs: vec![Ok(job)],
        custom_data_files: Ok(vec![]),
        diagnostics: Vec::new(),
    })
    .changes
}

#[rstest::rstest]
#[case::created(None, "")]
#[case::edited(Some("// Generated by sofi\n// orig"), "// Generated by sofi\n// mine")]
fn stale_plan_does_not_overwrite_an_edited_output(#[case] old: Option<&str>, #[case] edit: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ui.rs");
    old.map(|text| fs::write(&path, text)).transpose().unwrap();
    let new = "// Generated by sofi\n// next".to_owned();
    let changes = reconciled(CodegenChanges {
        root: dir.path().to_owned(),
        write: BTreeMap::from([(path.clone(), (old.map(str::to_owned), new))]),
        ..CodegenChanges::default()
    });
    fs::write(&path, edit).unwrap();
    let result = commit::apply(changes, &BTreeMap::new(), drop);
    assert_eq!(fs::read_to_string(&path).unwrap(), edit);
    assert_eq!(result, Err(file::Error::Write { path, cause: ErrorKind::AlreadyExists.into() }));
}

#[test]
fn stale_plan_does_not_delete_a_foreign_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("obsolete.rs");
    let old = "// Generated by sofi";
    fs::write(&path, old).unwrap();
    let changes = reconciled(CodegenChanges {
        root: dir.path().to_owned(),
        write: BTreeMap::from([(dir.path().join("new.rs"), (None, old.to_owned()))]),
        remove: BTreeMap::from([(path.clone(), old.to_owned())]),
        ..CodegenChanges::default()
    });
    fs::write(&path, b"mine").unwrap();
    let result = commit::apply(changes, &BTreeMap::new(), drop);
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(result, Err(file::Error::Write { path, cause: ErrorKind::AlreadyExists.into() }));
}

#[rstest::rstest]
#[case::write("mod.rs", b"mine")]
#[case::removal("obsolete.rs", &[0xff])]
fn publication_rechecks_destinations_after_staging(#[case] name: &str, #[case] edit: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("btn.rs");
    let module = dir.path().join("mod.rs");
    let obsolete = dir.path().join("obsolete.rs");
    let changed = dir.path().join(name);
    let old = "// Generated by sofi\n// old";
    let new = "// Generated by sofi";
    fs::write(&module, old).unwrap();
    fs::write(&obsolete, old).unwrap();
    let changes = reconciled(CodegenChanges {
        root: dir.path().to_owned(),
        write: BTreeMap::from([
            (first.clone(), (None, new.to_owned())),
            (module.clone(), (Some(old.to_owned()), new.to_owned())),
        ]),
        remove: BTreeMap::from([(obsolete.clone(), old.to_owned())]),
        ..CodegenChanges::default()
    });
    let result = commit::apply(changes, &BTreeMap::new(), |event| {
        if event == Event::Wrote(first.clone()) {
            fs::write(&changed, edit).unwrap();
        }
    });
    assert_eq!(fs::read(&changed).unwrap(), edit);
    assert_eq!(fs::read_to_string(&first).unwrap(), new);
    if changed == module {
        assert_eq!(fs::read_to_string(obsolete).unwrap(), old);
    } else {
        assert_eq!(fs::read_to_string(module).unwrap(), new);
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    assert_eq!(
        result,
        Err(file::Error::Write { path: changed, cause: ErrorKind::AlreadyExists.into() })
    );
}

#[cfg(unix)]
#[test]
fn a_report_rechecks_its_removals() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("old.rs");
    std::os::unix::fs::symlink(dir.path().join("absent"), &link).unwrap();
    let changes = FileChanges::new().with_generated_remove(link.clone(), dir.path().to_owned());
    assert_eq!(commit::apply(changes, &BTreeMap::new(), drop), Err(file::Error::Symlink { link }));
}

#[test]
fn a_stale_registry_edit_leaves_both_project_files_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("sofi.toml");
    let registry = dir.path().join(".npmrc");
    fs::write(&registry, "# old").unwrap();
    let originals = [&config, &registry]
        .into_iter()
        .map(|path| (path.clone(), filesystem::read_file(path)))
        .collect();
    let changes = FileChanges::new()
        .with_project_edit(config.clone(), b"planned".to_vec(), Expected::OriginalRead)
        .with_write(
            registry.clone(),
            b"planned".to_vec(),
            WritePolicy::guarded_project(Expected::OriginalRead, 1),
        );
    fs::write(&registry, "# concurrent edit").unwrap();
    assert_eq!(
        commit::apply(changes, &originals, drop),
        Err(file::Error::ConfigChanged { path: registry.clone() })
    );
    assert_eq!(fs::read(registry).unwrap(), b"# concurrent edit");
    assert_eq!(filesystem::read_file(&config), Ok(file::File::Missing { path: config }));
}

#[cfg(unix)]
#[test]
fn a_config_file_that_is_a_link_keeps_its_link() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real.toml"), dir.path().join("sofi.toml"));
    fs::write(&real, "old").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let originals = BTreeMap::from([(link.clone(), filesystem::read_file(&link))]);
    let changes =
        FileChanges::new().with_project_edit(link.clone(), b"new".to_vec(), Expected::OriginalRead);
    commit::apply(changes, &originals, drop).unwrap();
    assert_eq!(
        (fs::read_to_string(&real).unwrap(), fs::symlink_metadata(&link).unwrap().is_symlink()),
        ("new".to_owned(), true)
    );
}

#[cfg(unix)]
#[test]
fn copied_vendor_file_is_isolated_clamps_permissions_and_rejects_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let vendor = dir.path().join("vendor");
    let src = dir.path().join("cache/kit@1.0.0/run.js");
    let dst = vendor.join("kit@1.0.0/run.js");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    fs::write(&src, "export const v = 1;\n").unwrap();
    filesystem::chmod(&src, 0o777).unwrap();

    let changes = FileChanges::new().with_copy(
        file::CopyPair { from: src.clone(), to: dst.clone() },
        Some(vendor.clone()),
        Some(0o755),
    );
    commit::apply(changes, &BTreeMap::new(), drop).unwrap();
    assert_eq!(fs::read_to_string(&dst).unwrap(), "export const v = 1;\n");
    assert_eq!(fs::metadata(&dst).unwrap().permissions().mode() & 0o7777, 0o755);

    // Destination must remain independent from source even under CoW clones.
    fs::write(&dst, "export const v = 2;\n").unwrap();
    assert_eq!(fs::read_to_string(&src).unwrap(), "export const v = 1;\n");

    // Staging a copy through a destination or source symlink is rejected.
    let link = dir.path().join("link.js");
    std::os::unix::fs::symlink(&src, &link).unwrap();
    let symlink_src = FileChanges::new().with_copy(
        file::CopyPair { from: link.clone(), to: dst.clone() },
        Some(vendor.clone()),
        Some(0o644),
    );
    assert_eq!(
        commit::apply(symlink_src, &BTreeMap::new(), drop),
        Err(file::Error::Symlink { link })
    );

    fs::remove_file(&dst).unwrap();
    std::os::unix::fs::symlink(dir.path().join("outside.js"), &dst).unwrap();
    let symlink_dst = FileChanges::new().with_copy(
        file::CopyPair { from: src, to: dst.clone() },
        Some(vendor),
        Some(0o644),
    );
    assert_eq!(
        commit::apply(symlink_dst, &BTreeMap::new(), drop),
        Err(file::Error::Symlink { link: dst })
    );
}
