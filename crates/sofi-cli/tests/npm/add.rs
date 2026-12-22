use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::TestResult;

/// `sofi <command> <args>` in `dir` with the cache `dir/cache` and an empty
/// home.
fn sofi(dir: &Path, command: &str, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg(command)
        .args(args)
        .arg("--cache")
        .arg(dir.join("cache"))
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

/// A project whose `.npmrc` says `npmrc` and whose `sofi.toml` says `config`
/// (none when empty).
fn project(npmrc: &str, config: &str) -> TestResult<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(tmp.path().join(".npmrc"), npmrc)?;
    (!config.is_empty())
        .then(|| std::fs::write(tmp.path().join("sofi.toml"), config))
        .transpose()?;
    Ok(tmp)
}

/// The string at the JSON `pointer` into `sofi.toml` of `dir`.
fn value(dir: &Path, pointer: &str) -> TestResult<Option<String>> {
    let table: serde_json::Value =
        toml_edit::de::from_str(&std::fs::read_to_string(dir.join("sofi.toml"))?)?;
    Ok(table.pointer(pointer).and_then(serde_json::Value::as_str).map(str::to_owned))
}

/// A tempdir holding `app/` (the project, with a registry-routing `.npmrc`)
/// and `ui-kit/`: the package.json `package_json` and, when it names one, the
/// built `dist` of the `ui-kit` fixture.
fn app_beside_library(
    registry: &str,
    package_json: &str,
    with_manifest: bool,
) -> TestResult<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    let app = root.path().join("app");
    let library = root.path().join("ui-kit");
    std::fs::create_dir_all(&app)?;
    std::fs::create_dir_all(library.join("dist"))?;
    std::fs::write(app.join(".npmrc"), format!("registry={registry}\n"))?;
    std::fs::write(library.join("package.json"), package_json)?;
    with_manifest
        .then(|| {
            Command::new("cp")
                .arg("-R")
                .arg(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../tests/fixtures/ui-kit/dist/."),
                )
                .arg(library.join("dist"))
                .status()
        })
        .transpose()?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::Command};

    use rstest::rstest;

    use crate::{
        npm::add::{app_beside_library, project, sofi, value},
        support::{KIT, MiniRegistry, cached_dir, stderr, stdout},
    };

    /// The lines of the file `sofi gen` wrote in `dir`, without what the comparison ignores.
    fn lines(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("src/ui_kit.rs"))
            .unwrap()
            .lines()
            .skip(1)
            .map(str::to_owned)
            .collect::<Vec<String>>()
    }

    #[test]
    fn adding_a_package_to_an_empty_project_pins_its_tree_and_generates() {
        // given an empty project whose .npmrc routes everything to the registry
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();

        // when the kit is added and sofi gen runs
        let added = sofi(project.path(), "add", &[KIT]).unwrap();
        let generated = sofi(project.path(), "gen", &[]).unwrap();

        // then the entry has the latest version as a caret range, the whole tree is
        // pinned with its integrity, the cache holds it and gen writes the module
        let text = stderr(&added);
        assert!(added.status.success(), "{text}");
        let at = |pointer: &str| value(project.path(), pointer);
        assert_eq!(at("/dependencies/@acme~1ui-kit/version").unwrap().as_deref(), Some("^1.1.0"));
        assert_eq!(
            at("/dependencies/@acme~1ui-kit/output").unwrap().as_deref(),
            Some("src/ui_kit.rs")
        );
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.1.0"));
        assert_eq!(at("/pins/@acme~1icons/version").unwrap().as_deref(), Some("1.2.0"));
        assert_eq!(at("/pins/lit/version").unwrap().as_deref(), Some("3.3.1"));
        assert!(at("/pins/lit/integrity").unwrap().is_some_and(|hash| hash.starts_with("sha512-")));
        assert!(cached_dir(project.path(), KIT).unwrap().is_dir());
        assert!(cached_dir(project.path(), "lit").unwrap().is_dir());
        assert!(stdout(&added).contains("+ lit 3.3.1"), "{}", stdout(&added));
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert!(project.path().join("src/ui_kit.rs").is_file());
    }

    #[rstest]
    #[case::missing("", "src/kit.rs")]
    #[case::custom(", output = 'src/widgets.rs'", "src/widgets.rs")]
    fn adding_a_backend_generates_at_the_configured_or_default_output(
        #[case] output_field: &str,
        #[case] expected: &str,
    ) {
        let config = format!("[dependencies]\nkit = {{ path = './kit'{output_field} }}\n");
        let project = project("", &config).unwrap();
        let dir = project.path();
        std::fs::create_dir(dir.join("kit")).unwrap();
        std::fs::write(
            dir.join("kit/package.json"),
            r#"{"name":"kit","version":"1.0.0","customElements":"elements.json"}"#,
        )
        .unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/bare.json"),
            dir.join("kit/elements.json"),
        )
        .unwrap();

        let added = sofi(dir, "add", &["./kit", "--backend", "maud"]).unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(value(dir, "/dependencies/kit/backend").unwrap().as_deref(), Some("maud"));
        let generated = sofi(dir, "gen", &[]).unwrap();
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert!(dir.join(expected).is_file());
    }

    #[test]
    fn adding_keeps_the_comments_and_the_other_entries_of_the_file() {
        // given a sofi.toml with comments and a path dependency
        let registry = MiniRegistry::start(None).unwrap();
        let kept = "# generated types of the shop\n[dependencies]\n# the local library\nlocal = { path = \"local\", output = \"src/local.rs\" }\n";
        let project = project(&format!("registry={}\n", registry.url), kept).unwrap();
        std::fs::create_dir(project.path().join("local")).unwrap();
        std::fs::write(project.path().join("local/package.json"), r#"{ "name": "local" }"#)
            .unwrap();

        // when the kit is added
        let added = sofi(project.path(), "add", &[KIT]).unwrap();

        // then everything that was there is still there, unchanged
        assert!(added.status.success(), "{}", stderr(&added));
        let text = std::fs::read_to_string(project.path().join("sofi.toml")).unwrap();
        assert!(text.starts_with(kept), "{text}");
        assert_eq!(
            value(project.path(), "/dependencies/@acme~1ui-kit/version").unwrap().as_deref(),
            Some("^1.1.0")
        );
    }

    #[test]
    fn adding_to_a_cargo_toml_edits_its_table_and_leaves_the_rest() {
        // given a Cargo.toml that holds the config, and no sofi.toml
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let head = "# the app\n[package]\nname = \"app\"  # kept\nversion = \"0.1.0\"\n\n[package.metadata.sofi.dependencies]\n";
        let tail = "\n[profile.release]\nlto = true\n";
        std::fs::write(project.path().join("Cargo.toml"), format!("{head}{tail}")).unwrap();

        // when the kit is added
        let added = sofi(project.path(), "add", &[KIT]).unwrap();

        // then the table has the entry and the pins, the rest is as it was, and no sofi.toml is made
        assert!(added.status.success(), "{}", stderr(&added));
        let text = std::fs::read_to_string(project.path().join("Cargo.toml")).unwrap();
        assert!(text.starts_with(head), "{text}");
        assert!(text.ends_with(tail), "{text}");
        assert!(text.contains("\"@acme/ui-kit\" = { version = \"^1.1.0\""), "{text}");
        assert!(text.contains("[package.metadata.sofi.pins]\n"), "{text}");
        assert!(!project.path().join("sofi.toml").exists());
    }

    #[cfg(unix)]
    #[test]
    fn registry_edit_refuses_an_occupied_npmrc_name_before_creating_config() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        std::fs::create_dir(dir.join("home")).unwrap();
        std::fs::write(dir.join("home/.npmrc"), format!("registry={}\n", registry.url)).unwrap();
        let target = dir.join("absent");
        let npmrc = dir.join(".npmrc");
        std::os::unix::fs::symlink(&target, &npmrc).unwrap();
        let added = sofi(dir, "add", &["--registry", &registry.url, KIT]).unwrap();
        assert_eq!(added.status.code(), Some(2), "{}", stderr(&added));
        assert!(stderr(&added).contains(".npmrc changed"), "{}", stderr(&added));
        assert_eq!(std::fs::read_link(npmrc).unwrap(), target);
        assert!(!target.exists());
        assert!(!dir.join("sofi.toml").exists());
    }

    #[test]
    fn registry_adds_the_scope_line_to_the_npmrc_and_nothing_else() {
        // given a default registry and a private one that no .npmrc line routes
        let public = MiniRegistry::start(None).unwrap();
        let private = MiniRegistry::start(None).unwrap();
        let routed = format!("registry={}\n", public.url);
        let project = project(&routed, "").unwrap();

        // when the kit is added with --registry
        let added = sofi(project.path(), "add", &["--registry", &private.url, KIT]).unwrap();
        let again = sofi(project.path(), "add", &["--registry", &private.url, KIT]).unwrap();

        // then .npmrc gained exactly the scope line, once, and the private registry
        // was the one asked for the kit
        assert!(added.status.success(), "{}", stderr(&added));
        assert!(again.status.success(), "{}", stderr(&again));
        assert_eq!(
            std::fs::read_to_string(project.path().join(".npmrc")).unwrap(),
            format!("{routed}@acme:registry={}\n", private.url)
        );
        assert_eq!(private.authorizations().first(), Some(&None));
    }

    #[rstest]
    #[case::unscoped_registry(&["--registry", "http://127.0.0.1:1", "lit"], &["scope"])]
    #[case::registry_that_is_no_url(
        &["--registry", "npm.acme.dev", KIT],
        &["invalid value for '--registry <URL>'", "provide an absolute registry URL"],
    )]
    fn a_bad_add_is_an_error_that_writes_nothing(#[case] args: &[&str], #[case] expected: &[&str]) {
        let project = project("", "").unwrap();

        let added = sofi(project.path(), "add", args).unwrap();

        let text = stderr(&added);
        let missing =
            expected.iter().copied().filter(|needle| !text.contains(needle)).collect::<Vec<_>>();
        assert_eq!(added.status.code(), Some(2), "{text}");
        assert_eq!(missing, Vec::<&str>::new(), "{text}");
        assert_eq!(std::fs::read_to_string(project.path().join(".npmrc")).unwrap(), "");
        assert!(!project.path().join("sofi.toml").exists());
    }

    #[test]
    fn adding_a_name_again_changes_its_range_and_pins_and_says_so() {
        // given the kit added with the maud backend, at its latest version
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let first = sofi(project.path(), "add", &["--backend", "maud", KIT]).unwrap();

        // when it is added again with another range and no other flag
        let again = sofi(project.path(), "add", &["@acme/ui-kit@~1.0.0"]).unwrap();

        // then the range and the pin change, the backend and the output stay, and
        // the output says what changed
        assert!(first.status.success(), "{}", stderr(&first));
        assert!(again.status.success(), "{}", stderr(&again));
        let at = |pointer: &str| value(project.path(), pointer);
        assert_eq!(at("/dependencies/@acme~1ui-kit/version").unwrap().as_deref(), Some("~1.0.0"));
        assert_eq!(at("/dependencies/@acme~1ui-kit/backend").unwrap().as_deref(), Some("maud"));
        assert_eq!(
            at("/dependencies/@acme~1ui-kit/output").unwrap().as_deref(),
            Some("src/ui_kit.rs")
        );
        assert_eq!(at("/pins/@acme~1ui-kit/version").unwrap().as_deref(), Some("1.0.0"));
        assert!(stdout(&again).contains("~ @acme/ui-kit 1.1.0 -> 1.0.0"), "{}", stdout(&again));
    }

    #[test]
    fn adding_what_the_cache_holds_asks_each_packument_once() {
        // given the kit added, so the cache holds it and its tree
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let first = sofi(project.path(), "add", &[KIT]).unwrap();
        assert!(first.status.success(), "{}", stderr(&first));
        drop(registry.authorizations());

        // when it is added again
        let again = sofi(project.path(), "add", &[KIT]).unwrap();

        // then the registry is asked only the packument of each of the three
        // packages by the resolver: the digest is known, the cache has the package
        assert!(again.status.success(), "{}", stderr(&again));
        assert_eq!(registry.authorizations().len(), 3);
    }

    #[rstest::rstest]
    #[case::downloaded(&[&[KIT][..]], true)]
    #[case::quiet(&[&[KIT, "-q"][..]], false)]
    #[case::cached(&[&[KIT][..], &[KIT][..]], false)]
    fn a_package_is_told_installed_only_when_it_is_downloaded(
        #[case] runs: &[&[&str]],
        #[case] reports_install: bool,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();

        let last = runs
            .iter()
            .map(|args| sofi(project.path(), "add", args).unwrap())
            .collect::<Vec<_>>()
            .pop()
            .unwrap();

        assert_eq!(stderr(&last).contains("install"), reports_install, "{}", stderr(&last));
    }

    #[test]
    fn adding_an_entry_again_unchanged_writes_and_says_no_file() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let first = sofi(project.path(), "add", &[KIT]).unwrap();
        assert!(first.status.success(), "{}", stderr(&first));

        let again = sofi(project.path(), "add", &[KIT]).unwrap();

        assert!(again.status.success(), "{}", stderr(&again));
        assert!(!stderr(&again).contains("wrote "), "{}", stderr(&again));
    }

    #[test]
    fn adding_a_library_directory_pins_its_dependencies_without_a_lock_file() {
        // given a project next to a library directory that depends on lit and has
        // no package-lock.json
        let registry = MiniRegistry::start(None).unwrap();
        let mut package: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/ui-kit/package.json"))
                .unwrap();
        package["peerDependencies"] = serde_json::json!({"missing-peer": "^1"});
        package["peerDependenciesMeta"] = serde_json::json!({"missing-peer": {"optional": true}});
        let root = app_beside_library(&registry.url, &package.to_string(), true).unwrap();
        let app = root.path().join("app");
        let flagged = tempfile::tempdir().unwrap();

        // when the directory is added and sofi gen runs
        let added = sofi(&app, "add", &["../ui-kit"]).unwrap();
        let generated = sofi(&app, "gen", &[]).unwrap();
        let by_flag = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["gen", "--manifest"])
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tests/fixtures/ui-kit/dist/custom-elements.json"),
            )
            .args(["-o", "src/ui_kit.rs", "--cache"])
            .arg(app.join("cache"))
            .current_dir(flagged.path())
            .output()
            .unwrap();

        // then the entry has the path as given, lit is pinned with its integrity
        // and cached, the types resolve as the manifest's do, and the import map
        // names the pinned lit
        assert!(added.status.success(), "{}", stderr(&added));
        let at = |pointer: &str| value(&app, pointer);
        assert_eq!(
            at("/dependencies/@sofi-fixtures~1ui-kit/path").unwrap().as_deref(),
            Some("../ui-kit")
        );
        assert_eq!(
            at("/dependencies/@sofi-fixtures~1ui-kit/output").unwrap().as_deref(),
            Some("src/ui_kit.rs")
        );
        assert_eq!(at("/pins/lit/version").unwrap().as_deref(), Some("3.3.1"));
        assert!(at("/pins/lit/integrity").unwrap().is_some_and(|hash| hash.starts_with("sha512-")));
        assert!(cached_dir(&app, "lit").unwrap().is_dir());
        assert!(
            stdout(&added).contains("+ @sofi-fixtures/ui-kit (path ../ui-kit)"),
            "{}",
            stdout(&added)
        );
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert!(by_flag.status.success(), "{}", stderr(&by_flag));
        let (configured, flagged) = (lines(&app), lines(flagged.path()));
        let not_map = |line: &&String| !line.starts_with("pub const IMPORT_MAP");
        let (types, expected): (Vec<_>, Vec<_>) =
            (configured.iter().filter(not_map).collect(), flagged.iter().filter(not_map).collect());
        assert_eq!(types.iter().zip(&expected).find(|(a, b)| a != b), None);
        assert_eq!(types.len(), expected.len());
        assert!(
            configured
                .iter()
                .any(|line| line.starts_with("pub const IMPORT_MAP") && line.contains("lit@3.3.1")),
            "{configured:?}"
        );
    }

    #[test]
    fn a_registry_entry_and_a_path_library_asking_incompatible_ranges_conflict() {
        // given a project that depends on a registry package wanting lit ^2, next
        // to a library directory wanting lit ^3.1.0
        let registry = MiniRegistry::start(None).unwrap();
        let root = app_beside_library(
            &registry.url,
            r#"{ "name": "@sofi-fixtures/ui-kit", "version": "1.0.0", "customElements": "./dist/custom-elements.json", "dependencies": { "lit": "^3.1.0" } }"#,
            true,
        ).unwrap();
        let app = root.path().join("app");
        let first = sofi(&app, "add", &["@acme/legacy"]).unwrap();
        let before = std::fs::read_to_string(app.join("sofi.toml")).unwrap();

        // when the directory is added
        let added = sofi(&app, "add", &["../ui-kit"]).unwrap();

        // then it fails naming both askers and leaves the config file alone
        assert!(first.status.success(), "{}", stderr(&first));
        let text = stderr(&added);
        assert_eq!(added.status.code(), Some(2), "{text}");
        assert!(
            text.contains("^2.0.0 asked by @acme/legacy@1.0.0")
                && text.contains("^3.1.0 asked by the library at ../ui-kit"),
            "{text}"
        );
        assert_eq!(std::fs::read_to_string(app.join("sofi.toml")).unwrap(), before);
    }

    #[rstest]
    #[case::without_custom_elements(
        r#"{ "name": "plain" }"#,
        false,
        &[],
        &["package.json", "customElements"],
    )]
    #[case::with_registry(
        r#"{ "name": "@sofi-fixtures/ui-kit", "customElements": "./dist/custom-elements.json" }"#,
        true,
        &["--registry", "http://127.0.0.1:1"],
        &["path"],
    )]
    fn a_bad_library_directory_is_an_error_that_writes_nothing(
        #[case] package_json: &str,
        #[case] with_manifest: bool,
        #[case] flags: &[&str],
        #[case] expected: &[&str],
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let root = app_beside_library(&registry.url, package_json, with_manifest).unwrap();
        let app = root.path().join("app");

        let added = sofi(&app, "add", &[flags, &["../ui-kit"]].concat()).unwrap();

        let text = stderr(&added);
        let missing =
            expected.iter().copied().filter(|needle| !text.contains(needle)).collect::<Vec<_>>();
        assert_eq!(added.status.code(), Some(2), "{text}");
        assert_eq!(missing, Vec::<&str>::new(), "{text}");
        assert!(!app.join("sofi.toml").exists());
        assert_eq!(
            std::fs::read_to_string(app.join(".npmrc")).unwrap(),
            format!("registry={}\n", registry.url)
        );
    }

    #[test]
    fn a_directory_name_is_looked_up_beside_the_config_file() {
        // given a library directory inside the project, and a config file in a
        // directory other than the one sofi runs in
        let registry = MiniRegistry::start(None).unwrap();
        let root = tempfile::tempdir().unwrap();
        let library = root.path().join("project/libs/kit");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(
            library.join("package.json"),
            r#"{ "name": "kit", "customElements": "./cem.json" }"#,
        )
        .unwrap();
        std::fs::write(root.path().join("project/.npmrc"), format!("registry={}\n", registry.url))
            .unwrap();

        // when the name is added with --config
        let added =
            sofi(root.path(), "add", &["--config", "project/sofi.toml", "libs/kit"]).unwrap();

        // then it is a path dependency, not a registry package
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(
            value(&root.path().join("project"), "/dependencies/kit/path").unwrap().as_deref(),
            Some("libs/kit")
        );
    }

    #[test]
    fn adding_a_package_keeps_the_pins_of_the_others() {
        // given lit pinned at 3.0.0 under ^3.0.0, which 3.3.1 also satisfies
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let first = sofi(project.path(), "add", &["lit@~3.0.0"]).unwrap();
        let config = std::fs::read_to_string(project.path().join("sofi.toml")).unwrap();
        std::fs::write(project.path().join("sofi.toml"), config.replace("~3.0.0", "^3.0.0"))
            .unwrap();

        // when the icons are added
        let added = sofi(project.path(), "add", &["@acme/icons"]).unwrap();

        // then lit stays at 3.0.0 and only the icons are said
        assert!(first.status.success(), "{}", stderr(&first));
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(value(project.path(), "/pins/lit/version").unwrap().as_deref(), Some("3.0.0"));
        let report = stdout(&added);
        assert!(report.contains("+ @acme/icons 1.2.0"), "{report}");
        assert!(!report.contains("lit"), "{report}");
    }

    fn project_with_pinned_dependencies(registry: &MiniRegistry) -> tempfile::TempDir {
        // given lit pinned at 3.0.0 and the icons at 1.0.0, under ranges that
        // newer versions also satisfy
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let lit = sofi(project.path(), "add", &["lit@~3.0.0"]).unwrap();
        let icons = sofi(project.path(), "add", &["@acme/icons@~1.0.0"]).unwrap();
        assert!(lit.status.success(), "{}", stderr(&lit));
        assert!(icons.status.success(), "{}", stderr(&icons));
        let config = std::fs::read_to_string(project.path().join("sofi.toml")).unwrap();
        std::fs::write(project.path().join("sofi.toml"), config.replace('~', "^")).unwrap();
        project
    }

    #[test]
    fn adding_a_package_moves_only_the_pins_that_must_move() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project_with_pinned_dependencies(&registry);

        // when the kit, which needs lit ^3.1.0, is added
        let added = sofi(project.path(), "add", &[KIT]).unwrap();

        // then lit moves, the icons stay, and the output says only that
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(value(project.path(), "/pins/lit/version").unwrap().as_deref(), Some("3.3.1"));
        assert_eq!(
            value(project.path(), "/pins/@acme~1icons/version").unwrap().as_deref(),
            Some("1.0.0")
        );
        let report = stdout(&added);
        assert!(report.contains("~ lit 3.0.0 -> 3.3.1"), "{report}");
        assert!(report.contains("+ @acme/ui-kit 1.1.0"), "{report}");
        assert!(!report.contains("icons"), "{report}");
    }

    #[test]
    fn quiet_add_json_reports_only_the_pin_for_a_package_without_elements() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url), "").unwrap();
        let args = ["lit", "-q", "--format", "json"];

        let added = sofi(project.path(), "add", &args).unwrap();

        assert!(added.status.success(), "{}", stderr(&added));
        assert!(added.stderr.is_empty(), "{}", stderr(&added));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&added.stdout).unwrap(),
            serde_json::json!({"kind": "added", "name": "lit", "version": "3.3.1"})
        );

        let unchanged = sofi(project.path(), "add", &args).unwrap();

        assert!(unchanged.status.success(), "{}", stderr(&unchanged));
        assert!(unchanged.stdout.is_empty(), "{}", stdout(&unchanged));
        assert!(unchanged.stderr.is_empty(), "{}", stderr(&unchanged));
    }

    #[test]
    fn add_json_reports_only_the_pins_that_change() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project_with_pinned_dependencies(&registry);
        let args = [KIT, "--format", "json"];

        let added = sofi(project.path(), "add", &args).unwrap();

        assert!(added.status.success(), "{}", stderr(&added));
        let records = stdout(&added)
            .lines()
            .map(serde_json::from_str::<serde_json::Value>)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            records,
            [
                serde_json::json!({"kind": "added", "name": KIT, "version": "1.1.0"}),
                serde_json::json!({"kind": "updated", "name": "lit", "from": "3.0.0", "to": "3.3.1"}),
            ]
        );
        assert_eq!(value(project.path(), "/pins/lit/version").unwrap().as_deref(), Some("3.3.1"));
        assert_eq!(
            value(project.path(), "/pins/@acme~1ui-kit/version").unwrap().as_deref(),
            Some("1.1.0")
        );
        assert_eq!(
            value(project.path(), "/pins/@acme~1icons/version").unwrap().as_deref(),
            Some("1.0.0")
        );
        assert!(stderr(&added).contains("[pins]:"), "{}", stderr(&added));

        let unchanged = sofi(project.path(), "add", &args).unwrap();

        assert!(unchanged.status.success(), "{}", stderr(&unchanged));
        assert!(unchanged.stdout.is_empty(), "{}", stdout(&unchanged));
        assert!(!stderr(&unchanged).contains("wrote "), "{}", stderr(&unchanged));
    }

    #[test]
    fn add_rejects_duplicate_formats() {
        let project = project("", "").unwrap();
        let output =
            sofi(project.path(), "add", &[KIT, "--format", "json", "--format", "text"]).unwrap();

        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("--format"), "{}", stderr(&output));
        assert!(!project.path().join("sofi.toml").exists());
    }
}
