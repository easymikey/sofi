//! `sofi update` on the built binary against a local registry: which pins move
//! within the ranges of `sofi.toml`, and what it says about them.

use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{Added, KIT, MiniRegistry};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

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
    use super::*;

    /// A project that added `specs` (each asking `~1.0.0`, which pins 1.0.0).
    fn added(registry: &MiniRegistry, specs: &[&str]) -> Added {
        let added = registry.add(specs, None).unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        added
    }

    #[test]
    fn updating_moves_a_pin_within_its_range_and_says_what_changed() {
        // given the kit pinned at 1.0.0 under ^1.0.0, whose cached 1.0.0 manifest
        // has no element
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        std::fs::write(
            dir.join("cache/npm/@acme/ui-kit@1.0.0/dist/custom-elements.json"),
            r#"{ "schemaVersion": "1.0.0", "modules": [] }"#,
        )
        .unwrap();

        // when everything is updated
        let updated = update(dir, &[]).unwrap();

        // then the pin is 1.1.0, the range is as written, the output names the
        // version change and the elements the new version adds
        assert!(updated.status.success(), "{}", stderr(&updated));
        let at = |pointer: &str| value(dir, pointer);
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.1.0"));
        assert_eq!(at("/dependencies/@acme~1ui-kit/version").unwrap().as_deref(), Some("^1.0.0"));
        assert!(dir.join("cache/npm/@acme/ui-kit@1.1.0").is_dir());
        let said = stdout(&updated);
        assert!(said.contains("~ @acme/ui-kit 1.0.0 -> 1.1.0"), "{said}");
        assert!(said.contains("additive <"), "{said}");
        assert!(said.contains("> element added"), "{said}");
    }

    #[test]
    fn updating_lists_the_attribute_changes_of_an_element_that_stays() {
        // given the kit pinned at 1.0.0 under ^1.0.0, whose cached 1.0.0 manifest
        // calls the attribute `count` by another name
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        let old = dir.join("cache/npm/@acme/ui-kit@1.0.0/dist/custom-elements.json");
        let text = std::fs::read_to_string(&old).unwrap();
        std::fs::write(&old, text.replace("\"name\": \"count\"", "\"name\": \"tally\"")).unwrap();

        // when everything is updated
        let updated = update(dir, &[]).unwrap();

        // then the output lists the attribute change, not only added elements
        assert!(updated.status.success(), "{}", stderr(&updated));
        let said = stdout(&updated);
        assert!(said.contains("breaking <ui-button> attribute `tally` removed"), "{said}");
    }

    #[test]
    fn a_manifest_the_generator_refuses_keeps_the_generators_text() {
        // given the kit pinned at 1.0.0 under ^1.0.0, whose cached 1.0.0 manifest
        // is no JSON
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        std::fs::write(dir.join("cache/npm/@acme/ui-kit@1.0.0/dist/custom-elements.json"), "{")
            .unwrap();

        // when everything is updated
        let updated = update(dir, &[]).unwrap();

        // then the warning carries what the generator said of the manifest
        assert!(updated.status.success(), "{}", stderr(&updated));
        let said = stdout(&updated);
        assert!(said.contains("cannot generate from @acme/ui-kit@1.0.0: "), "{said}");
        assert!(said.contains("cannot parse the manifest"), "{said}");
    }

    #[test]
    fn a_cached_old_version_that_fails_its_integrity_is_not_described() {
        // given the kit pinned at 1.0.0 under ^1.0.0, whose cached 1.0.0 holds
        // another digest than its pin
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        std::fs::write(dir.join("cache/npm/@acme/ui-kit@1.0.0/.sofi-integrity"), "sha512-tampered")
            .unwrap();

        // when everything is updated
        let updated = update(dir, &[]).unwrap();

        // then the pin moves and the elements are not compared, as a warning that
        // says the old version is not in the cache
        assert!(updated.status.success(), "{}", stderr(&updated));
        let said = stdout(&updated);
        assert!(said.contains("~ @acme/ui-kit 1.0.0 -> 1.1.0"), "{said}");
        assert!(said.contains("⚠ cannot compare the elements of @acme/ui-kit"), "{said}");
        assert!(said.contains("@acme/ui-kit 1.0.0 is not in the cache"), "{said}");
        assert!(!said.contains("element added"), "{said}");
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
        let said = stdout(&updated);
        assert!(said.contains("current"), "{said}");
        assert!(!said.contains("->"), "{said}");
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
        let said = stdout(&updated);
        assert!(said.contains("~ @acme/icons 1.0.0 -> 1.2.0"), "{said}");
        assert!(!said.contains("ui-kit"), "{said}");
    }

    #[test]
    fn updating_one_name_moves_another_pin_only_when_it_no_longer_fits() {
        // given lit pinned at 3.0.0 under a range raised to ^3.1.0 by hand, and
        // the icons and the kit pinned at 1.0.0 under ^1.0.0
        let registry = MiniRegistry::start(None).unwrap();
        let added = added(&registry, &["lit@~3.0.0", "@acme/icons@~1.0.0", "@acme/ui-kit@~1.0.0"]);
        let dir = added.project.path();
        loosen_ranges(dir).unwrap();
        let text = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        std::fs::write(dir.join("sofi.toml"), text.replace("~3.0.0", "^3.1.0")).unwrap();

        // when only the icons are updated
        let updated = update(dir, &["@acme/icons"]).unwrap();

        // then the icons move, lit moves into its range, and the kit, which
        // still fits, stays
        assert!(updated.status.success(), "{}", stderr(&updated));
        let at = |pointer: &str| value(dir, pointer);
        assert_eq!(at("/pins/@acme~1icons/version").unwrap().as_deref(), Some("1.2.0"));
        assert_eq!(at("/pins/lit/version").unwrap().as_deref(), Some("3.3.1"));
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.0.0"));
        let said = stdout(&updated);
        assert!(said.contains("~ @acme/icons 1.0.0 -> 1.2.0"), "{said}");
        assert!(said.contains("~ lit 3.0.0 -> 3.3.1"), "{said}");
        assert!(!said.contains("ui-kit"), "{said}");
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
        let served = value(dir, "/pins/lit/integrity").unwrap().ok_or("lit is not pinned").unwrap();
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            config
                .replace(&served, &crate::shared::tarball_integrity("lit/lit-2.8.0.tgz").unwrap()),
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
        assert!(text.contains("  × the registry changed the tarball of lit 3.3.1\n  help: check it, then run again with --accept-tarball-change"), "{text}");
        assert_eq!(kept, before);
        assert!(accepted.status.success(), "{}", stderr(&accepted));
        assert_eq!(value(dir, "/pins/lit/integrity").unwrap(), Some(served));
        let said = stdout(&accepted);
        assert!(said.contains("lit@3.3.1 tarball changed"), "{said}");
    }
}
