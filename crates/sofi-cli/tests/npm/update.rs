use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{AddRun, KIT, MiniRegistry, TestResult, cached_dir, stderr, stdout};

/// `sofi update <args>` in `dir` with the cache `dir/cache` and an empty home.
fn update(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("update")
        .args(args)
        .arg("--cache")
        .arg(dir.join("cache"))
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

/// The string at the JSON `pointer` into `sofi.toml` of `dir`.
fn value(dir: &Path, pointer: &str) -> TestResult<Option<String>> {
    let table: toml::Table = std::fs::read_to_string(dir.join("sofi.toml"))?.parse()?;
    Ok(serde_json::to_value(table)?
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned))
}

/// `sofi.toml` of `dir` with every `~1.0.0` range written as `^1.0.0`: the
/// pins stay at 1.0.0 while a newer version fits.
fn loosen_ranges(dir: &Path) -> TestResult {
    let text = std::fs::read_to_string(dir.join("sofi.toml"))?;
    Ok(std::fs::write(dir.join("sofi.toml"), text.replace("~1.0.0", "^1.0.0"))?)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    /// A project that added `specs` (each asking `~1.0.0`, which pins 1.0.0).
    fn added(registry: &MiniRegistry, specs: &[&str]) -> AddRun {
        let added = registry.add(specs, None).unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        added
    }

    const MANIFEST: &str = "dist/custom-elements.json";

    fn write_empty_manifest(kit: &Path) {
        std::fs::write(kit.join(MANIFEST), r#"{ "schemaVersion": "1.0.0", "modules": [] }"#)
            .unwrap();
    }

    fn rename_attribute(kit: &Path) {
        let text = std::fs::read_to_string(kit.join(MANIFEST)).unwrap();
        std::fs::write(
            kit.join(MANIFEST),
            text.replace("\"name\": \"count\"", "\"name\": \"tally\""),
        )
        .unwrap();
    }

    fn write_invalid_manifest(kit: &Path) {
        std::fs::write(kit.join(MANIFEST), "{").unwrap();
    }

    fn remove_cached_package(kit: &Path) {
        std::fs::remove_dir_all(kit).unwrap();
    }

    #[rstest]
    #[case::moves_a_pin_within_its_range(
        write_empty_manifest,
        &["~ @acme/ui-kit 1.0.0 -> 1.1.0", "minor <", "> element added"],
        &[]
    )]
    #[case::lists_attribute_changes(
        rename_attribute,
        &["major <ui-button> attribute `tally` removed"],
        &[]
    )]
    #[case::old_version_gone_from_the_cache(
        remove_cached_package,
        &["~ @acme/ui-kit 1.0.0 -> 1.1.0"],
        &["element added", "⚠", "is not in the cache", "cannot generate"]
    )]
    fn update_compares_the_cached_library_with_the_new_version(
        #[case] tamper: fn(&Path),
        #[case] present: &[&str],
        #[case] absent: &[&str],
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        tamper(&cached_dir(dir, KIT).unwrap());

        let updated = update(dir, &[]).unwrap();

        assert!(updated.status.success(), "{}", stderr(&updated));
        let at = |pointer: &str| value(dir, pointer).unwrap();
        assert_eq!(
            (at("/pins/@acme~1ui-kit/version"), at("/dependencies/@acme~1ui-kit/version")),
            (Some("1.1.0".to_owned()), Some("^1.0.0".to_owned()))
        );
        assert!(cached_dir(dir, KIT).unwrap().is_dir());
        let stdout = stdout(&updated);
        let missing =
            present.iter().copied().filter(|needle| !stdout.contains(needle)).collect::<Vec<_>>();
        let unwanted =
            absent.iter().copied().filter(|needle| stdout.contains(needle)).collect::<Vec<_>>();
        assert_eq!((missing, unwanted), (vec![], vec![]), "{stdout}");
    }

    #[rstest]
    #[case::keeps_the_generators_text(
        write_invalid_manifest,
        &["cannot generate from @acme/ui-kit@1.0.0: ", "cannot parse the manifest"]
    )]
    #[case::old_version_gone_from_the_cache(
        remove_cached_package,
        &["⚠ cannot compare the elements of @acme/ui-kit", "@acme/ui-kit@1.0.0 is not in the cache"]
    )]
    fn a_warning_of_an_update_goes_to_stderr(#[case] tamper: fn(&Path), #[case] present: &[&str]) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        tamper(&cached_dir(dir, KIT).unwrap());

        let updated = update(dir, &[]).unwrap();

        let stderr = stderr(&updated);
        let missing =
            present.iter().copied().filter(|needle| !stderr.contains(needle)).collect::<Vec<_>>();
        assert_eq!(missing, Vec::<&str>::new(), "{stderr}");
    }

    fn json_records(text: &str) -> Vec<serde_json::Value> {
        text.lines().map(serde_json::from_str).collect::<Result<_, _>>().unwrap()
    }

    #[rstest]
    #[case::normal(&["--format", "json"], false)]
    #[case::quiet(&["-q", "--format", "json"], true)]
    fn update_json_reports_pin_and_element_changes_then_empty_stdout(
        #[case] args: &[&str],
        #[case] quiet: bool,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        rename_attribute(&cached_dir(dir, KIT).unwrap());
        let updated = update(dir, args).unwrap();

        assert!(updated.status.success(), "{}", stderr(&updated));
        let records = json_records(&stdout(&updated));
        let (pin, elements) = records.split_first().unwrap();
        assert_eq!(
            pin,
            &serde_json::json!({"kind": "updated", "name": KIT, "from": "1.0.0", "to": "1.1.0"})
        );
        assert!(
            elements.iter().all(|change| change["kind"] == "change" && change["package"] == KIT)
        );
        assert!(
            elements.contains(&serde_json::json!({
                "kind": "change", "package": KIT, "magnitude": "major", "tag": "ui-button",
                "change": "attribute `tally` removed"
            })),
            "{elements:?}"
        );
        assert_eq!(value(dir, "/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.1.0"));
        assert_eq!(updated.stderr.is_empty(), quiet, "{}", stderr(&updated));
        assert_eq!(stderr(&updated).contains("[pins]:"), !quiet);
        let before = std::fs::read(dir.join("sofi.toml")).unwrap();

        let unchanged = update(dir, args).unwrap();

        assert!(unchanged.status.success(), "{}", stderr(&unchanged));
        assert!(unchanged.stdout.is_empty(), "{}", stdout(&unchanged));
        assert!(!stderr(&unchanged).contains("wrote "));
        assert_eq!(unchanged.stderr.is_empty(), quiet, "{}", stderr(&unchanged));
        assert_eq!(std::fs::read(dir.join("sofi.toml")).unwrap(), before);
    }

    #[test]
    fn quiet_update_json_reports_a_comparison_warning_on_stderr() {
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        remove_cached_package(&cached_dir(dir, KIT).unwrap());

        let updated = update(dir, &["--format", "json", "-q"]).unwrap();

        assert!(updated.status.success(), "{}", stderr(&updated));
        assert_eq!(
            json_records(&stdout(&updated)),
            [serde_json::json!({"kind": "updated", "name": KIT, "from": "1.0.0", "to": "1.1.0"})]
        );
        let reported = stderr(&updated);
        let records = json_records(&reported);
        assert_eq!(records.len(), 1, "{reported}");
        assert_eq!(records[0]["kind"], "warning");
        assert_eq!(records[0]["message"], "cannot compare the elements of @acme/ui-kit");
    }

    #[test]
    fn quiet_update_json_reports_an_unknown_name_on_stderr() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = added(&registry, &[KIT]);

        let updated =
            update(project.project.path(), &["@acme/nope", "-q", "--format", "json"]).unwrap();

        assert_eq!(updated.status.code(), Some(2), "{}", stderr(&updated));
        assert!(updated.stdout.is_empty(), "{}", stdout(&updated));
        let error = serde_json::from_slice::<serde_json::Value>(&updated.stderr).unwrap();
        assert_eq!(error["kind"], "error");
        assert!(error["message"].as_str().unwrap().contains("@acme/nope"));
    }

    #[test]
    fn updating_within_a_range_that_excludes_the_newer_version_changes_nothing() {
        // given the kit pinned at 1.0.0 under ~1.0.0
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        let before = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();

        // when everything is updated
        let updated = update(dir, &[]).unwrap();

        // then the file is as it was and the output says everything is current
        assert!(updated.status.success(), "{}", stderr(&updated));
        assert_eq!(std::fs::read_to_string(dir.join("sofi.toml")).unwrap(), before);
        let stdout = stdout(&updated);
        assert!(stdout.contains("current"), "{stdout}");
        assert!(!stdout.contains("->"), "{stdout}");
    }

    #[test]
    fn updating_one_name_leaves_the_other_pins_alone() {
        // given the kit and the icons both pinned one version behind their ranges
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0", "@acme/icons@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();

        // when only the icons are updated
        let updated = update(dir, &["@acme/icons"]).unwrap();

        // then the icons move to 1.2.0 and the kit stays at 1.0.0
        assert!(updated.status.success(), "{}", stderr(&updated));
        let at = |pointer: &str| value(dir, pointer);
        assert_eq!(at("/pins/@acme~1icons/version").unwrap().as_deref(), Some("1.2.0"));
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.0.0"));
        let stdout = stdout(&updated);
        assert!(stdout.contains("~ @acme/icons 1.0.0 -> 1.2.0"), "{stdout}");
        assert!(!stdout.contains("ui-kit"), "{stdout}");
    }

    #[rstest]
    #[case::one_name_leaves_the_others(
        &["@acme/ui-kit@~1.0.0", "@acme/icons@~1.0.0"],
        &["~ @acme/icons 1.0.0 -> 1.2.0"],
        &["ui-kit"],
        &[("/pins/@acme~1icons/version", "1.2.0"), ("/pins/@acme~1ui-kit/version", "1.0.0")],
    )]
    #[case::another_pin_moves_only_when_it_no_longer_fits(
        &["lit@~3.0.0", "@acme/icons@~1.0.0", "@acme/ui-kit@~1.0.0"],
        &["~ @acme/icons 1.0.0 -> 1.2.0", "~ lit 3.0.0 -> 3.3.1"],
        &["ui-kit"],
        &[
            ("/pins/@acme~1icons/version", "1.2.0"),
            ("/pins/lit/version", "3.3.1"),
            ("/pins/@acme~1ui-kit/version", "1.0.0"),
        ],
    )]
    fn updating_the_icons_alone(
        #[case] specs: &[&str],
        #[case] present: &[&str],
        #[case] absent: &[&str],
        #[case] pins: &[(&str, &str)],
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, specs);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        let text = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        std::fs::write(dir.join("sofi.toml"), text.replace("~3.0.0", "^3.1.0")).unwrap();

        let updated = update(dir, &["@acme/icons"]).unwrap();

        assert!(updated.status.success(), "{}", stderr(&updated));
        let stdout = stdout(&updated);
        let missing =
            present.iter().copied().filter(|needle| !stdout.contains(needle)).collect::<Vec<_>>();
        let unwanted =
            absent.iter().copied().filter(|needle| stdout.contains(needle)).collect::<Vec<_>>();
        assert_eq!((missing, unwanted), (vec![], vec![]), "{stdout}");
        let actual = pins
            .iter()
            .map(|(pointer, _)| (*pointer, value(dir, pointer).unwrap()))
            .collect::<Vec<_>>();
        let expected = pins
            .iter()
            .map(|(pointer, version)| (*pointer, Some((*version).to_owned())))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn updating_an_unknown_name_is_an_error_that_writes_nothing() {
        // given the kit added
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &[KIT]);
        let dir = added.project.path();
        let before = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();

        // when another name is updated
        let updated = update(dir, &["@acme/nope"]).unwrap();

        // then it fails naming it and the file is untouched
        let text = stderr(&updated);
        assert_eq!(updated.status.code(), Some(2), "{text}");
        assert!(text.contains("@acme/nope"), "{text}");
        assert_eq!(std::fs::read_to_string(dir.join("sofi.toml")).unwrap(), before);
    }

    #[test]
    fn a_tarball_the_registry_changed_under_a_pinned_version_stops_the_update() {
        // given the kit added, and lit pinned with a digest the registry no longer
        // serves for 3.3.1
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &[KIT]);
        let dir = added.project.path();
        let registry_integrity =
            value(dir, "/pins/lit/integrity").unwrap().ok_or("lit is not pinned").unwrap();
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            config.replace(
                &registry_integrity,
                &crate::support::tarball_integrity("lit/lit-2.8.0.tgz").unwrap(),
            ),
        )
        .unwrap();
        let before = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();

        // when the icons are updated, then again accepting the change
        let refused = update(dir, &["@acme/icons"]).unwrap();
        let kept = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        let accepted = update(dir, &["@acme/icons", "--accept-tarball-change"]).unwrap();

        // then the first run fails naming lit and writes nothing, the second pins
        // the served digest and says so
        let text = stderr(&refused);
        assert!(!refused.status.success(), "{text}");
        assert!(text.contains("  × the registry changed the tarball of lit@3.3.1\n  help: check it, then run again with --accept-tarball-change"), "{text}");
        assert_eq!(kept, before);
        assert!(accepted.status.success(), "{}", stderr(&accepted));
        assert_eq!(value(dir, "/pins/lit/integrity").unwrap(), Some(registry_integrity));
        let stdout = stdout(&accepted);
        assert!(stdout.contains("lit@3.3.1 tarball changed"), "{stdout}");
    }
}
