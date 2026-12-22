use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::TestResult;

/// `sofi remove <args>` in `dir` with an empty home.
fn remove(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("remove")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

/// The string at the JSON `pointer` into `sofi.toml` of `dir`.
fn value(dir: &Path, pointer: &str) -> TestResult<Option<String>> {
    let table: serde_json::Value =
        toml_edit::de::from_str(&std::fs::read_to_string(dir.join("sofi.toml"))?)?;
    Ok(table.pointer(pointer).and_then(serde_json::Value::as_str).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::io::Write as _;
    #[cfg(unix)]
    use std::{path::Path, process::Command};

    use rstest::rstest;
    use serde_json::Value;

    use crate::{
        npm::remove::{remove, value},
        support::{ICONS, KIT, MiniRegistry, stderr, stdout},
    };

    #[test]
    fn removing_preserves_a_locked_config_and_succeeds_on_retry() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("sofi.toml");
        let lock = project.path().join("sofi.toml.sofi-lock");
        let config = "[dependencies]\ngone = '1'\n";
        std::fs::write(&path, config).unwrap();
        std::fs::write(&lock, "another writer").unwrap();

        let refused = remove(project.path(), &["gone"]).unwrap();
        assert_eq!(refused.status.code(), Some(2));
        assert!(stderr(&refused).contains("sofi.toml.sofi-lock"), "{}", stderr(&refused));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), config);
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "another writer");

        std::fs::remove_file(lock).unwrap();
        let removed = remove(project.path(), &["gone"]).unwrap();
        assert!(removed.status.success(), "{}", stderr(&removed));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "[dependencies]\n");
    }

    #[rstest]
    #[case::missing("kept")]
    #[case::unreadable_directory("kept/package.json")]
    fn removing_with_a_broken_library_manifest_keeps_the_pins(#[case] directory: &str) {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        std::fs::create_dir_all(dir.join(directory)).unwrap();
        let path = dir.join("sofi.toml");
        let config = "[dependencies]\ngone = { path = 'gone' }\nkept = { path = 'kept' }\n[pins]\nlit = { version = '3.0.0', integrity = 'sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==' }\n";
        std::fs::write(&path, config).unwrap();

        let removed = remove(dir, &["gone", "--quiet", "--format", "json"]).unwrap();

        assert!(removed.status.success(), "{}", stderr(&removed));
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            config.replace("gone = { path = 'gone' }\n", "")
        );
        let warning: Value = serde_json::from_slice(&removed.stderr).unwrap();
        assert_eq!(warning["kind"], "warning");
        assert_eq!(warning["message"], "cannot prune the pins");
        assert!(warning["causes"].to_string().contains("package.json"), "{warning}");
        assert_eq!(warning["help"], "run sofi update");
    }

    #[cfg(unix)]
    fn edit_while_reading_manifest(pipe: &Path, config: &Path, edited: &str) {
        let mut manifest = std::fs::OpenOptions::new().write(true).open(pipe).unwrap();
        std::fs::write(config, edited).unwrap();
        manifest.write_all(br#"{"name":"keep"}"#).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn removing_refuses_to_overwrite_a_concurrent_cargo_toml_edit() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("Cargo.toml");
        let original = "[package]\nversion = '0.1.0'\n[package.metadata.sofi.dependencies]\ngone = '1'\nkeep = { path = 'keep' }\n";
        let edited = original.replace("0.1.0", "0.2.0");
        std::fs::write(&path, original).unwrap();
        let package = project.path().join("keep");
        std::fs::create_dir(&package).unwrap();
        let pipe = package.join("package.json");
        assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());

        // The pipe opens when remove reads the path library, after it has read Cargo.toml.
        let editor_path = path.clone();
        let editor_text = edited.clone();
        // Only join after checking the edit: a failed remove may never open the FIFO.
        let editor = std::thread::Builder::new()
            .name("manifest-editor".to_owned())
            .spawn(move || edit_while_reading_manifest(&pipe, &editor_path, &editor_text))
            .unwrap();
        let removed = remove(project.path(), &["gone"]).unwrap();

        assert_eq!(std::fs::read_to_string(path).unwrap(), edited);
        editor.join().unwrap();
        assert_eq!(removed.status.code(), Some(2), "{}", stderr(&removed));
        assert!(stderr(&removed).contains("Cargo.toml changed"), "{}", stderr(&removed));
        assert_eq!(stdout(&removed), "");
    }

    #[rstest]
    #[case::text(
        &[],
        "- @acme/ui-kit 1.1.0\n- lit 3.3.1\nsrc/ui_kit.rs is no longer generated; delete it if unused\n",
    )]
    #[case::json(
        &["--format", "json"],
        concat!(
            "{\"kind\":\"pruned\",\"name\":\"@acme/ui-kit\",\"version\":\"1.1.0\"}\n",
            "{\"kind\":\"pruned\",\"name\":\"lit\",\"version\":\"3.3.1\"}\n",
            "{\"kind\":\"unused_output\",\"path\":\"src/ui_kit.rs\"}\n",
        ),
    )]
    fn removing_a_package_drops_its_entry_and_unused_pins_and_keeps_the_comments(
        #[case] args: &[&str],
        #[case] expected: &str,
    ) {
        // given the icons and the kit added, a comment on top of the file and the
        // kit's generated module on disk
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[ICONS, KIT], None).unwrap();
        let dir = added.project.path();
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        std::fs::write(dir.join("sofi.toml"), format!("# shop types\n{config}")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/ui_kit.rs"), "// generated\n").unwrap();

        // when the kit is removed
        let removed = remove(dir, &[&[KIT], args].concat()).unwrap();

        // then its entry and the pins nothing needs are gone, the icons stay, the
        // comment stays, each removed pin is said, and the module is left alone
        assert!(added.status.success(), "{}", stderr(&added));
        assert!(removed.status.success(), "{}", stderr(&removed));
        let text = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(text.starts_with("# shop types\n"), "{text}");
        let at = |pointer: &str| value(dir, pointer);
        assert_eq!(at("/dependencies/@acme~1ui-kit/version").unwrap(), None);
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap(), None);
        assert_eq!(at("/pins/lit/version").unwrap(), None);
        // the icons have no customElements: a bare range
        assert_eq!(at("/dependencies/@acme~1icons").unwrap().as_deref(), Some("^1.2.0"));
        assert_eq!(at("/pins/@acme~1icons/version").unwrap().as_deref(), Some("1.2.0"));
        assert_eq!(stdout(&removed), expected);
        assert!(dir.join("src/ui_kit.rs").is_file());
    }

    #[rstest]
    #[case::text(false)]
    #[case::json(true)]
    fn removing_an_unknown_name_lists_the_dependencies_and_writes_nothing(#[case] json: bool) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[KIT], None).unwrap();
        let dir = added.project.path();
        let before = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        let args = if json { &["@acme/nope", "--format", "json"][..] } else { &["@acme/nope"][..] };
        let removed = remove(dir, args).unwrap();
        let text = stderr(&removed);
        assert_eq!(removed.status.code(), Some(2), "{text}");
        assert_eq!(stdout(&removed), "");
        assert!(text.contains("@acme/nope") && text.contains(KIT), "{text}");
        assert_eq!(std::fs::read_to_string(dir.join("sofi.toml")).unwrap(), before);
        if json {
            let error: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(error["kind"], "error");
            assert_eq!(error["help"], "the entries are @acme/ui-kit");
        }
    }

    #[rstest]
    #[case::text(false)]
    #[case::json(true)]
    fn removing_without_the_registry_keeps_the_pins_and_warns(#[case] json: bool) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[ICONS, KIT], None).unwrap();
        let dir = added.project.path();
        std::fs::write(dir.join(".npmrc"), "registry=http://127.0.0.1:9/\n").unwrap();
        let args = if json { &[KIT, "--quiet", "--format", "json"][..] } else { &[KIT][..] };
        let removed = remove(dir, args).unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        assert!(removed.status.success(), "{}", stderr(&removed));
        let at = |pointer: &str| value(dir, pointer);
        assert_eq!(at("/dependencies/@acme~1ui-kit/version").unwrap(), None);
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.1.0"));
        assert_eq!(at("/pins/lit/version").unwrap().as_deref(), Some("3.3.1"));
        if json {
            assert_eq!(
                stdout(&removed),
                "{\"kind\":\"unused_output\",\"path\":\"src/ui_kit.rs\"}\n"
            );
            let warning: Value = serde_json::from_slice(&removed.stderr).unwrap();
            assert_eq!(warning["kind"], "warning");
            assert_eq!(warning["severity"], "warning");
            assert_eq!(warning["message"], "cannot prune the pins");
            let causes = warning["causes"].as_array().unwrap();
            assert_eq!(causes.len(), 1);
            assert!(causes[0].as_str().unwrap().contains(ICONS), "{warning}");
            assert_eq!(warning["labels"], serde_json::json!([]));
            assert_eq!(warning["related"], serde_json::json!([]));
            assert_eq!(warning["help"], "run sofi update");
        } else {
            let out = stdout(&removed);
            assert!(out.contains("warning: cannot prune the pins"), "{out}");
            assert!(out.contains("help: run sofi update"), "{out}");
        }
    }
}
