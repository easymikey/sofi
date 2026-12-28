use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use sofi_core::integrity::Integrity;

use crate::support::TestResult;

fn ui_kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ui-kit")
}

/// `sofi gen` in `dir` with an empty cache, so the run reads nothing outside
/// the test.
fn gen_in(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("gen")
        .args(args)
        .arg("--cache")
        .arg(dir.join("cache"))
        .current_dir(dir)
        .output()
}

/// A cache in `dir` holding lit 3.3.1, which the ui-kit fixture depends on,
/// and the directory it is in.
fn cache_lit(dir: &Path) -> TestResult<PathBuf> {
    let integrity = crate::support::tarball_integrity("lit/lit-3.3.1.tgz")?.parse::<Integrity>()?;
    let package = dir.join("cache/npm").join(integrity.cache_path());
    std::fs::create_dir_all(&package)?;
    std::fs::write(package.join("package.json"), r#"{ "name": "lit" }"#)?;
    Ok(package)
}

fn lit_pin() -> io::Result<String> {
    let integrity = crate::support::tarball_integrity("lit/lit-3.3.1.tgz")?;
    Ok(format!("\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{integrity}\" }}\n"))
}

/// A project in a temporary directory whose `sofi.toml` is `config`.
fn project(config: &str) -> TestResult<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(tmp.path().join("sofi.toml"), config)?;
    Ok(tmp)
}

/// `sofi vendor` into `dir` from the project `project`.
fn vendor(project: &Path, dir: &str) -> io::Result<Output> {
    sofi_in(project, &["vendor", dir])
}

fn sofi_in(project: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(args)
        .arg("--cache")
        .arg(project.join("cache"))
        .current_dir(project)
        .output()
}

/// A project whose path library `ui` has the package.json `package_json` and
/// the file `index.js`.
fn project_with_library(package_json: &str) -> TestResult<tempfile::TempDir> {
    let project =
        project("[dependencies]\n\"ui\" = { path = \"ui\", output = \"src/ui.rs\" }\n[pins]\n")?;
    std::fs::create_dir(project.path().join("ui"))?;
    std::fs::write(project.path().join("ui/package.json"), package_json)?;
    std::fs::write(project.path().join("ui/index.js"), "export {}")?;
    Ok(project)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::{io, path::Path, process::Command};

    use rstest::rstest;

    use crate::{
        path_dependency::{
            cache_lit, gen_in, lit_pin, project, project_with_library, sofi_in, ui_kit, vendor,
        },
        support::{TestResult, stderr},
        sync_and_bundle::{copy_dir_all, fixture},
    };

    /// The lines of the file `sofi gen` wrote in `dir`, without what the comparison ignores.
    fn body(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("src/ui.rs"))
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("pub const IMPORT_MAP"))
            .map(str::to_owned)
            .collect::<Vec<String>>()
    }

    #[rstest]
    #[case::broken_json(b"{", "SOFI0526")]
    #[case::wrong_type(br#"{"customElements":false}"#, "SOFI0526")]
    #[case::null_field(br#"{"customElements":null}"#, "SOFI0526")]
    #[case::not_an_object(b"[]", "SOFI0526")]
    #[case::not_utf8(b"\xff", "SOFI0100")]
    fn cached_package_kind_rejects_bad_metadata(#[case] bytes: &[u8], #[case] code: &str) {
        let config = format!("[dependencies]\nlit = '^3'\n{}", lit_pin().unwrap());
        let project = project(&config).unwrap();
        let root = project.path();
        let file = cache_lit(root).unwrap().join("package.json");
        std::fs::write(&file, bytes).unwrap();

        let output = sofi_in(root, &["fetch"]).unwrap();
        let error = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(error.contains(code) && error.contains("package.json"), "{error}");
        assert_eq!(std::fs::read_to_string(root.join("sofi.toml")).unwrap(), config);
        assert_eq!(std::fs::read(file).unwrap(), bytes);
    }

    #[test]
    fn cached_package_kind_reports_the_first_metadata_failure_in_request_order() {
        let sri = crate::support::tarball_integrity("lit/lit-3.1.0.tgz").unwrap();
        let config = format!(
            "[dependencies]\nlit = '^3'\nalpha = '^3'\n{}alpha = {{ version = '3.1.0', integrity = '{sri}' }}\n",
            lit_pin().unwrap()
        );
        let project = project(&config).unwrap();
        let root = project.path();
        let alpha = crate::support::cached_dir(root, "alpha").unwrap();
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::write(alpha.join("package.json"), br#"{"customElements":false}"#).unwrap();
        std::fs::write(cache_lit(root).unwrap().join("package.json"), b"\xff").unwrap();

        let result = sofi_in(root, &["fetch"]).unwrap();
        let error = stderr(&result);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(error.contains("SOFI0526") && error.contains("customElements"), "{error}");
        assert!(!error.contains("SOFI0100"), "{error}");
        assert_eq!(std::fs::read_to_string(root.join("sofi.toml")).unwrap(), config);
    }

    #[test]
    fn a_path_dependency_generates_what_its_manifest_generates() {
        let library = ui_kit();
        let pin = lit_pin().unwrap();
        let by_flag = tempfile::tempdir().unwrap();
        let by_config = project(&format!(
            "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {:?}, backend = \"maud\", output = \"src/ui.rs\" }}\n{pin}",
            library.display()
        )).unwrap();
        cache_lit(by_config.path()).unwrap();
        cache_lit(by_flag.path()).unwrap();

        let configured = gen_in(by_config.path(), &[]).unwrap();
        let flagged = gen_in(
            by_flag.path(),
            &[
                "--manifest",
                library.join("dist/custom-elements.json").to_str().unwrap_or_default(),
                "-o",
                "src/ui.rs",
                "--backend",
                "maud",
            ],
        )
        .unwrap();

        assert!(configured.status.success(), "{}", stderr(&configured));
        assert!(flagged.status.success(), "{}", stderr(&flagged));
        // but for the import map, which names the pins and not the lock's tree
        assert_eq!(body(by_config.path()), body(by_flag.path()));
    }

    #[rstest]
    #[case::out_of_range(
        r#""dependencies":{"lit":"^4"}"#,
        "SOFI0523",
        "the pin 3.3.1 does not satisfy ^4"
    )]
    #[case::invalid_range(r#""peerDependencies":{"lit":"not a range"}"#, "SOFI0401", "lit")]
    #[case::not_a_range(r#""dependencies":{"lit":123}"#, "SOFI0526", "package.json")]
    fn gen_path_requirements_reject_bad_dependencies(
        #[case] fields: &str,
        #[case] code: &str,
        #[case] detail: &str,
    ) {
        let project = owned_project();
        let root = project.path();
        let config = format!(
            "[dependencies]\nui = {{ path = 'ui', output = 'ui.rs' }}\n{}",
            lit_pin().unwrap()
        );
        std::fs::write(root.join("sofi.toml"), &config).unwrap();
        let json = format!(r#"{{"name":"ui","customElements":"c.json",{fields}}}"#);
        std::fs::write(root.join("ui/package.json"), json).unwrap();
        cache_lit(root).unwrap();

        let result = gen_in(root, &[]).unwrap();
        let error = stderr(&result);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(error.contains(code) && error.contains(detail), "{error}");
        assert!(!root.join("ui.rs").exists());
        assert_eq!(std::fs::read_to_string(root.join("sofi.toml")).unwrap(), config);
    }

    #[test]
    fn gen_path_requirements_allow_a_local_source_and_an_optional_peer_without_pins() {
        let project = owned_project();
        let root = project.path();
        std::fs::write(
            root.join("sofi.toml"),
            "[dependencies]\nui = { path = 'ui', output = 'ui.rs' }\npeer = { path = 'peer' }\n",
        )
        .unwrap();
        std::fs::create_dir(root.join("peer")).unwrap();
        std::fs::write(root.join("peer/package.json"), r#"{"name":"peer","version":"1.0.0"}"#)
            .unwrap();
        std::fs::write(
            root.join("ui/package.json"),
            r#"{
            "name":"ui", "customElements":"c.json", "dependencies":{"peer":"^1"},
            "peerDependencies":{"unused":"^1"}, "peerDependenciesMeta":{"unused":{"optional":true}}
        }"#,
        )
        .unwrap();
        let result = gen_in(root, &[]).unwrap();
        assert!(result.status.success(), "{}", stderr(&result));
        assert!(root.join("ui.rs").is_file());
    }

    fn served(root: &Path, imports: &serde_json::Value, key: &str) -> TestResult<String> {
        let url =
            imports.get(key).and_then(serde_json::Value::as_str).ok_or("missing specifier")?;
        Ok(std::fs::read_to_string(root.join(url.strip_prefix('/').ok_or("expected site path")?))?)
    }

    #[test]
    fn generated_imports_resolve_to_the_vendored_entry_and_wildcard_export() {
        let config = format!(
            "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {:?}, output = \"src/ui.rs\" }}\n{}",
            ui_kit().display(),
            lit_pin().unwrap()
        );
        let project = project(&config).unwrap();
        let dir = project.path();
        let package = cache_lit(dir).unwrap();
        std::fs::create_dir(package.join("dist")).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"lit","exports":{".":"./entry","./*":"./dist/*.js"}}"#,
        )
        .unwrap();
        std::fs::write(package.join("entry"), "export default 1").unwrap();
        std::fs::write(package.join("dist/button.js"), "export default 2").unwrap();
        let gen_output = gen_in(dir, &[]).unwrap();
        assert!(gen_output.status.success(), "{}", stderr(&gen_output));
        let copy = vendor(dir, "vendor").unwrap();
        assert!(copy.status.success(), "{}", stderr(&copy));
        let generated = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        let line = generated
            .lines()
            .find(|line| line.starts_with("pub const IMPORT_MAP"))
            .ok_or("missing import map")
            .unwrap();
        let literal = line
            .split_once(" = ")
            .ok_or("missing import map literal")
            .unwrap()
            .1
            .trim_end_matches(';');
        let json = serde_json::from_str::<String>(literal).unwrap();
        let map: serde_json::Value = serde_json::from_str(&json).unwrap();
        let imports = map.get("imports").ok_or("missing imports").unwrap();
        assert_eq!(served(dir, imports, "lit").unwrap(), "export default 1");
        assert_eq!(served(dir, imports, "lit/button").unwrap(), "export default 2");
    }

    #[rstest]
    #[case::library_dependency_without_a_pin(
        "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {lib:?}, output = \"src/ui.rs\" }}\n",
        None,
        &["× lit has no pin in [pins]", "  help: run sofi update"],
    )]
    #[case::key_that_is_not_the_package_name(
        "[dependencies]\n\"@acme/ui\" = {{ path = {lib:?}, output = \"src/ui.rs\" }}\n",
        None,
        &["@acme/ui", "@sofi-fixtures/ui-kit"],
    )]
    #[case::library_without_custom_elements(
        "[dependencies]\n\"@acme/ui\" = {{ path = \"ui\", output = \"src/ui.rs\" }}\n",
        Some(r#"{ "name": "@acme/ui" }"#),
        &["customElements", "package.json"],
    )]
    fn a_path_dependency_that_cannot_generate_is_a_problem(
        #[case] config: &str,
        #[case] package_json: Option<&str>,
        #[case] expected: &[&str],
    ) {
        let config = config
            .replace("{{", "{")
            .replace("}}", "}")
            .replace("{lib:?}", &format!("{:?}", ui_kit()));
        let project = project(&config).unwrap();
        package_json
            .map(|text| {
                std::fs::create_dir(project.path().join("ui"))?;
                std::fs::write(project.path().join("ui/package.json"), text)
            })
            .transpose()
            .unwrap();

        let output = gen_in(project.path(), &[]).unwrap();

        let text = stderr(&output);
        let missing =
            expected.iter().copied().filter(|needle| !text.contains(needle)).collect::<Vec<_>>();
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert_eq!(missing, Vec::<&str>::new(), "{text}");
        assert!(!project.path().join("src/ui.rs").exists());
    }

    #[test]
    fn vendor_copies_the_path_library_and_its_pinned_packages() {
        let pin = lit_pin().unwrap();
        let project = project(&format!(
            "[dependencies]\n\"@acme/ui\" = {{ path = \"ui\", output = \"src/ui.rs\" }}\n{pin}"
        ))
        .unwrap();
        std::fs::create_dir(project.path().join("ui")).unwrap();
        std::fs::write(
            project.path().join("ui/package.json"),
            r#"{ "name": "@acme/ui", "version": "1.0.0", "customElements": "c.json", "dependencies": { "lit": "3.3.1" } }"#,
        ).unwrap();
        std::fs::write(project.path().join("ui/index.js"), "export {}").unwrap();
        let lit = cache_lit(project.path()).unwrap();
        std::fs::write(lit.join("index.js"), "export {}").unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["vendor", "out", "--cache"])
            .arg(project.path().join("cache"))
            .current_dir(project.path())
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(project.path().join("out/@acme/ui@1.0.0/index.js").is_file());
        assert!(project.path().join("out/lit@3.3.1/index.js").is_file());
    }

    #[test]
    fn vendor_copies_a_library_of_thousands_of_files() {
        let project = project_with_library(
            r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();
        (0..3000)
            .try_for_each(|n| std::fs::write(project.path().join(format!("ui/f{n}.js")), "x"))
            .unwrap();

        let output = vendor(project.path(), "out").unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(project.path().join("out/ui@1.0.0/f2999.js").is_file());
    }

    #[rstest]
    #[case::same("vendor/ui@1.0.0")]
    #[case::nested("vendor/ui@1.0.0/source")]
    #[case::parent("vendor")]
    #[cfg(unix)]
    #[case::alias("alias/ui@1.0.0")]
    fn bundle_cleanup_rejects_source_overlap(#[case] source: &str) {
        let project = project(&format!(
            "[vendor]\ndir = 'vendor'\n[dependencies]\nui = {{ path = '{source}' }}\n"
        ))
        .unwrap();
        let root = project.path();
        #[cfg(unix)]
        std::os::unix::fs::symlink("vendor", root.join("alias")).unwrap();
        let vendor = root.join("vendor");
        std::fs::create_dir(&vendor).unwrap();
        let library = root.join(source);
        std::fs::create_dir_all(&library).unwrap();
        let manifest = r#"{"name":"ui","version":"1.0.0","main":"index.js"}"#;
        std::fs::write(library.join("package.json"), manifest).unwrap();
        std::fs::write(library.join("index.js"), "export {}").unwrap();

        let result = sofi_in(root, &["sync", "--bundle", "--offline"]).unwrap();

        assert!(library.join("index.js").is_file(), "{}", stderr(&result));
        assert_eq!(std::fs::read_to_string(library.join("package.json")).unwrap(), manifest);
        assert!(crate::sync_and_bundle::find_bundle_file(&vendor).is_none());
        assert_eq!(result.status.code(), Some(2));
        assert!(stderr(&result).contains("overlap"), "{}", stderr(&result));
    }

    #[test]
    fn bundle_cleanup_allows_a_sibling_with_the_same_prefix() {
        let project = project(
            "[vendor]\ndir = 'vendor'\n[dependencies]\nui = { path = 'vendor/ui@1.0.0-src' }\n",
        )
        .unwrap();
        let root = project.path();
        let source = root.join("vendor/ui@1.0.0-src");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","main":"index.js"}"#,
        )
        .unwrap();
        std::fs::write(source.join("index.js"), "export {}").unwrap();
        let initial = sofi_in(root, &["sync", "--offline"]).unwrap();
        assert!(initial.status.success(), "{}", stderr(&initial));
        let old = root.join("vendor/ui@1.0.0/index.js");
        assert!(old.is_file());

        let check = || sofi_in(root, &["sync", "--bundle", "--offline", "--check"]).unwrap();
        let drift = check();
        assert_eq!(drift.status.code(), Some(1), "{}", stderr(&drift));
        assert!(stderr(&drift).contains("index.js"));
        assert!(old.is_file());
        let bundled = sofi_in(root, &["sync", "--bundle", "--offline"]).unwrap();
        assert!(bundled.status.success(), "{}", stderr(&bundled));
        assert!(!old.exists());
        assert_eq!(std::fs::read(source.join("index.js")).unwrap(), b"export {}");
        assert_eq!(check().status.code(), Some(0));
    }

    #[rstest]
    #[case::foreign("notes.txt")]
    #[case::edited("index.js")]
    fn bundle_cleanup_preserves_user_bytes(#[case] name: &str) {
        let project =
            project("[vendor]\ndir = 'vendor'\n[dependencies]\nui = { path = 'ui' }\n").unwrap();
        let root = project.path();
        std::fs::create_dir(root.join("ui")).unwrap();
        std::fs::write(
            root.join("ui/package.json"),
            r#"{"name":"ui","version":"1.0.0","main":"index.js"}"#,
        )
        .unwrap();
        std::fs::write(root.join("ui/index.js"), "export {}").unwrap();
        let initial = sofi_in(root, &["sync", "--offline"]).unwrap();
        assert!(initial.status.success(), "{}", stderr(&initial));
        let package = root.join("vendor/ui@1.0.0");
        assert_eq!(std::fs::read(package.join("index.js")).unwrap(), b"export {}");
        assert!(!package.join("notes.txt").exists());
        let user = package.join(name);
        std::fs::write(&user, "user bytes").unwrap();

        let check = sofi_in(root, &["sync", "--offline", "--bundle", "--check"]).unwrap();
        assert_eq!(check.status.code(), Some(1), "{}", stderr(&check));
        assert_eq!(std::fs::read(&user).unwrap(), b"user bytes");
        let result = sofi_in(root, &["sync", "--offline", "--bundle"]).unwrap();
        assert!(
            user.is_file(),
            "lost {name}; check: {}; sync: {}",
            stderr(&check),
            stderr(&result)
        );
        assert_eq!(std::fs::read(user).unwrap(), b"user bytes");
    }

    fn owned_project() -> tempfile::TempDir {
        let project =
            project("[vendor]\ndir = 'vendor'\n[dependencies]\nui = { path = 'ui' }\n").unwrap();
        let source = project.path().join("ui");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(
            source.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","main":"index.js","customElements":"c.json"}"#,
        )
        .unwrap();
        std::fs::write(source.join("c.json"), r#"{"schemaVersion":"1.0.0","modules":[{"kind":"javascript-module","path":"index.js","declarations":[{"kind":"class","name":"Ui","tagName":"x-ui","customElement":true}]}]}"#).unwrap();
        std::fs::write(source.join("index.js"), "export {}").unwrap();
        project
    }

    fn owned_command(root: &Path, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(args)
            .args(["--cache", "cache"])
            .env("XDG_STATE_HOME", root.join("state"))
            .current_dir(root)
            .output()
            .unwrap()
    }

    #[cfg(unix)]
    #[rstest]
    #[case::vendor(&["vendor", "vendor/"])]
    #[case::used(&["vendor", "vendor/.", "--used"])]
    #[case::check(&["sync", "--offline", "--bundle", "--check"])]
    #[case::modules(&["sync", "--offline"])]
    #[case::bundle(&["sync", "--offline", "--bundle"])]
    fn boundary_vendor_root_link_is_not_an_output(#[case] args: &[&str]) {
        let project = owned_project();
        let root = project.path();
        let outside = root.join("elsewhere");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "mine").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("vendor")).unwrap();

        let result = owned_command(root, args);
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(stderr(&result).contains("SOFI0104"), "{}", stderr(&result));
        assert!(root.join("vendor").is_symlink());
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(outside).unwrap().count(), 1);
        assert!(!root.join("state").exists());
    }

    fn receipt(root: &Path) -> std::path::PathBuf {
        std::fs::read_dir(root.join("state/sofi/vendor-v1"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .unwrap()
    }

    #[rstest]
    #[case::sync(&["sync", "--offline"])]
    #[case::vendor(&["vendor", "vendor"])]
    fn vendor_ownership_follows_actual_publication_in_both_directions(#[case] initial: &[&str]) {
        let project = owned_project();
        let root = project.path();
        let preview = owned_command(root, &["sync", "--offline", "--check"]);
        assert_eq!(preview.status.code(), Some(1));
        assert!(!root.join("state").exists());
        assert!(!root.join("vendor").exists());
        let published = owned_command(root, initial);
        assert!(published.status.success(), "{}", stderr(&published));
        let module = root.join("vendor/ui@1.0.0/index.js");
        assert!(module.is_file());
        let history = std::fs::read(receipt(root)).unwrap();
        let repeated = owned_command(root, initial);
        assert!(repeated.status.success(), "{}", stderr(&repeated));
        let check = owned_command(root, &["sync", "--offline", "--check", "--bundle"]);
        assert_eq!(check.status.code(), Some(1));
        assert!(module.is_file());
        assert_eq!(std::fs::read(receipt(root)).unwrap(), history);
        let bundled = owned_command(root, &["sync", "--offline", "--bundle"]);
        assert!(bundled.status.success(), "{}", stderr(&bundled));
        let bundle = crate::sync_and_bundle::find_bundle_file(&root.join("vendor")).unwrap();
        assert!(!module.exists());
        let restored = owned_command(root, &["sync", "--offline"]);
        assert!(restored.status.success(), "{}", stderr(&restored));
        assert!(module.is_file());
        assert!(!bundle.exists());
    }

    #[rstest]
    #[case::lost_history(|_: &Path, history: &Path| std::fs::remove_file(history).unwrap())]
    #[case::untrusted_paths(|_: &Path, history: &Path| std::fs::write(history, r#"{"../ui/index.js":"owned"}"#).unwrap())]
    #[case::false_digest(|_: &Path, history: &Path| std::fs::write(history, format!(r#"{{"{}":"{}"}}"#, "0".repeat(64), "1".repeat(64))).unwrap())]
    #[case::replacement(|path: &Path, _: &Path| {
        let saved = std::fs::read(path).unwrap();
        let mut replacement = tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
        io::Write::write_all(&mut replacement, &saved).unwrap();
        replacement.as_file().set_permissions(std::fs::metadata(path).unwrap().permissions()).unwrap();
        let _file = replacement.persist(path).unwrap();
    })]
    fn vendor_ownership_requires_valid_history_and_original_file(#[case] alter: fn(&Path, &Path)) {
        let project = owned_project();
        let root = project.path();
        let initial = owned_command(root, &["sync", "--offline"]);
        assert!(initial.status.success(), "{}", stderr(&initial));
        let module = root.join("vendor/ui@1.0.0/index.js");
        alter(&module, &receipt(root));
        let check = owned_command(root, &["sync", "--offline", "--check", "--bundle"]);
        assert_eq!(check.status.code(), Some(1));
        let result = owned_command(root, &["sync", "--offline", "--bundle"]);
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(crate::sync_and_bundle::find_bundle_file(&root.join("vendor")).is_none());
        assert_eq!(std::fs::read(module).unwrap(), b"export {}");
        assert_eq!(std::fs::read(root.join("ui/index.js")).unwrap(), b"export {}");
    }

    #[cfg(unix)]
    #[rstest]
    #[case::same_bytes_and_permissions(false)]
    #[case::mode_only(true)]
    fn vendor_ownership_rejects_foreign_matches_and_changed_permissions(#[case] published: bool) {
        let project = owned_project();
        let root = project.path();
        let module = root.join("vendor/ui@1.0.0/index.js");
        if !published {
            std::fs::create_dir_all(module.parent().unwrap()).unwrap();
            std::fs::write(&module, "export {}").unwrap();
            std::fs::set_permissions(&module, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let initial = owned_command(root, &["sync", "--offline"]);
        assert!(initial.status.success(), "{}", stderr(&initial));
        if published {
            std::fs::set_permissions(&module, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let result = owned_command(root, &["sync", "--offline", "--bundle"]);
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(stderr(&result).contains("SOFI0805"), "{}", stderr(&result));
        assert_eq!(std::fs::read(&module).unwrap(), b"export {}");
        let expected = if published { 0o600 } else { 0o644 };
        assert_eq!(std::fs::metadata(module).unwrap().permissions().mode() & 0o777, expected);
        assert!(crate::sync_and_bundle::find_bundle_file(&root.join("vendor")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn vendor_ownership_rejects_a_link_inside_an_owned_package_before_writes() {
        let project = owned_project();
        let root = project.path();
        let initial = owned_command(root, &["sync", "--offline"]);
        assert!(initial.status.success(), "{}", stderr(&initial));
        let package = root.join("vendor/ui@1.0.0");
        let link = package.join("linked");
        std::os::unix::fs::symlink(root.join("ui"), &link).unwrap();
        let result = owned_command(root, &["sync", "--offline", "--bundle"]);
        assert_eq!(result.status.code(), Some(2));
        assert!(stderr(&result).contains("linked"));
        assert!(link.is_symlink());
        assert!(package.join("index.js").is_file());
        assert!(root.join("ui/index.js").is_file());
        assert!(crate::sync_and_bundle::find_bundle_file(&root.join("vendor")).is_none());
    }

    #[test]
    fn vendor_ownership_does_not_remove_an_edited_bundle_on_unbundle() {
        let project = owned_project();
        let root = project.path();
        let published = owned_command(root, &["vendor", "vendor", "--bundle"]);
        assert!(published.status.success(), "{}", stderr(&published));
        let bundle = crate::sync_and_bundle::find_bundle_file(&root.join("vendor")).unwrap();
        std::fs::write(&bundle, "edited").unwrap();
        let preview = owned_command(root, &["sync", "--offline", "--check"]);
        assert_eq!(preview.status.code(), Some(1));
        let result = owned_command(root, &["sync", "--offline"]);
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(stderr(&result).contains("SOFI0805"), "{}", stderr(&result));
        assert_eq!(std::fs::read(bundle).unwrap(), b"edited");
        assert!(!root.join("vendor/ui@1.0.0/index.js").exists());
    }

    #[rstest]
    #[case::check(&["sync", "--offline", "--bundle", "--check"])]
    #[case::publish(&["sync", "--offline", "--bundle"])]
    fn vendor_walk_rejects_an_unlistable_package_before_publication(#[case] args: &[&str]) {
        let project = owned_project();
        let root = project.path();
        let dir = root.join("vendor");
        std::fs::create_dir(&dir).unwrap();
        let blocked = dir.join("ui@1.0.0");
        std::fs::write(&blocked, "keep").unwrap();

        let result = owned_command(root, args);
        let error = stderr(&result);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(error.contains("ui@1.0.0") && error.contains("cannot read"), "{error}");
        assert_eq!(std::fs::read(blocked).unwrap(), b"keep");
        assert!(crate::sync_and_bundle::find_bundle_file(&dir).is_none());
    }

    #[cfg(unix)]
    #[rstest]
    #[case::check(&["sync", "--offline", "--bundle", "--check"])]
    #[case::publish(&["sync", "--offline", "--bundle"])]
    fn vendor_walk_reports_an_unreadable_subdirectory(#[case] args: &[&str]) {
        let project = owned_project();
        let root = project.path();
        let folder = root.join("vendor/ui@1.0.0/private");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("notes"), "keep").unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Privileged accounts can still list a directory with no permissions.
        let result = std::fs::read_dir(&folder).is_err().then(|| owned_command(root, args));
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let Some(result) = result else { return };
        let error = stderr(&result);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(error.contains("private") && error.contains("cannot read"), "{error}");
        assert_eq!(std::fs::read(folder.join("notes")).unwrap(), b"keep");
        assert!(crate::sync_and_bundle::find_bundle_file(&root.join("vendor")).is_none());
    }

    fn bundle_config(assets: &str) -> String {
        format!(
            "[dependencies]\nui = {{ path = \"ui\", loader = \"bundle\", bundle = \"dist/ui.min.js\"{assets} }}\npeer = {{ path = \"peer\" }}\n"
        )
    }

    #[rstest]
    #[case::other_map(r#", assets = ["dist/other.min.js.map"]"#)]
    #[case::asset_directory(r#", assets = ["dist"]"#)]
    #[case::extra_file(r#", assets = ["dist/ui.min.js.map", "dist/ui.js"]"#)]
    fn bundle_rejects_unrelated_assets(#[case] assets: &str) {
        let project = project(&bundle_config(assets)).unwrap();
        let output = vendor(project.path(), "out").unwrap();
        assert!(!output.status.success());
        assert!(stderr(&output).contains("companion .min.js.map"), "{}", stderr(&output));
        assert!(!project.path().join("out").exists());
    }

    #[test]
    fn bundle_source_map_is_explicit_and_retries_preserve_vendored_files() {
        let config = bundle_config("");
        let mapped = bundle_config(r#", assets = ["dist/ui.min.js.map"]"#);
        let project = project(&config).unwrap();
        let root = project.path();
        let dist = root.join("ui/dist");
        let map = dist.join("ui.min.js.map");
        let vendored = root.join("out/ui@1.0.0/dist");
        let bundle_bytes =
            b"customElements.define('x-ui',UI);\n//# sourceMappingURL=ui.min.js.map\r\n";
        let map_bytes = b"{\"version\":3,\"sources\":[\"../src/ui.js\"]}\r\n";
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::create_dir(root.join("peer")).unwrap();
        std::fs::write(root.join("ui/package.json"), r#"{"name":"ui","version":"1.0.0"}"#).unwrap();
        std::fs::write(
            root.join("peer/package.json"),
            r#"{"name":"peer","version":"2.0.0","customElements":"c.json"}"#,
        )
        .unwrap();
        std::fs::write(root.join("peer/peer.js"), "peer").unwrap();
        std::fs::write(dist.join("ui.min.js"), bundle_bytes).unwrap();
        std::fs::write(dist.join("ui.js"), "unbundled").unwrap();
        std::fs::write(&map, map_bytes).unwrap();

        let first = vendor(root, "out").unwrap();
        assert!(first.status.success(), "{}", stderr(&first));
        assert_eq!(std::fs::read(vendored.join("ui.min.js")).unwrap(), bundle_bytes);
        assert!(!vendored.join("ui.min.js.map").exists());
        assert!(!vendored.join("ui.js").exists());
        assert!(root.join("out/peer@2.0.0/peer.js").is_file());

        std::fs::write(root.join("sofi.toml"), &mapped).unwrap();
        std::fs::remove_file(&map).unwrap();
        let missing = vendor(root, "fresh").unwrap();
        assert!(!missing.status.success());
        assert!(stderr(&missing).contains("dist/ui.min.js.map"), "{}", stderr(&missing));
        assert!(!root.join("fresh").exists());

        std::fs::write(&map, map_bytes).unwrap();
        let selected = vendor(root, "out").unwrap();
        assert!(selected.status.success(), "{}", stderr(&selected));
        assert_eq!(std::fs::read(vendored.join("ui.min.js.map")).unwrap(), map_bytes);
        let retry = vendor(root, "out").unwrap();
        assert!(retry.status.success(), "{}", stderr(&retry));
        assert!(crate::support::stdout(&retry).contains("ui@1.0.0: 0 files written"));

        std::fs::write(root.join("sofi.toml"), config).unwrap();
        std::fs::write(dist.join("ui.min.js"), "updated").unwrap();
        let stale = vendor(root, "out").unwrap();
        assert!(!stale.status.success());
        assert!(stderr(&stale).contains("unexpected existing vendor file"), "{}", stderr(&stale));
        assert_eq!(std::fs::read(vendored.join("ui.min.js")).unwrap(), bundle_bytes);
        assert_eq!(std::fs::read(vendored.join("ui.min.js.map")).unwrap(), map_bytes);
    }

    #[test]
    fn vendor_copies_the_listed_assets_of_a_path_library_whatever_they_are() {
        let project = project(
            "[dependencies]\n\"ui\" = { path = \"ui\", output = \"src/ui.rs\", assets = [\"icons\"] }\n[pins]\n",
        )
        .unwrap();
        std::fs::create_dir_all(project.path().join("ui/icons/sub")).unwrap();
        std::fs::write(
            project.path().join("ui/package.json"),
            r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();
        std::fs::write(project.path().join("ui/index.js"), "export {}").unwrap();
        std::fs::write(project.path().join("ui/icons/sub/a.svg"), "<svg/>").unwrap();
        std::fs::write(project.path().join("ui/other.svg"), "<svg/>").unwrap();

        let output = vendor(project.path(), "out").unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(project.path().join("out/ui@1.0.0/icons/sub/a.svg").is_file());
        assert!(!project.path().join("out/ui@1.0.0/other.svg").exists());
    }

    #[test]
    fn vendor_refuses_an_asset_the_library_lacks() {
        let project = project(
            "[dependencies]\n\"ui\" = { path = \"ui\", output = \"src/ui.rs\", assets = [\"icons\"] }\n[pins]\n",
        )
        .unwrap();
        std::fs::create_dir(project.path().join("ui")).unwrap();
        std::fs::write(
            project.path().join("ui/package.json"),
            r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();

        let output = vendor(project.path(), "out").unwrap();

        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("ui lists the asset icons and the package has no such file"),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn vendor_refuses_a_pin_the_cache_lacks() {
        let project = project(&format!("[dependencies]\n{}", lit_pin().unwrap())).unwrap();

        let output = vendor(project.path(), "out").unwrap();

        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("  × lit@3.3.1 is not in the cache\n  help: run sofi fetch"),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn vendor_into_the_path_library_leaves_its_own_output_out() {
        let project = project(
            "[dependencies]\n\"@acme/ui\" = { path = \"ui\", output = \"src/ui.rs\" }\n[pins]\n",
        )
        .unwrap();
        std::fs::create_dir(project.path().join("ui")).unwrap();
        std::fs::write(
            project.path().join("ui/package.json"),
            r#"{ "name": "@acme/ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();
        std::fs::write(project.path().join("ui/index.js"), "export {}").unwrap();

        vendor(project.path(), "ui/public").unwrap();
        let second = vendor(project.path(), "ui/public").unwrap();

        assert!(second.status.success(), "{}", stderr(&second));
        assert!(
            String::from_utf8(second.stdout).unwrap().contains("@acme/ui@1.0.0: 0 files written")
        );
        assert!(!project.path().join("ui/public/@acme/ui@1.0.0/public").exists());
    }

    #[rstest]
    #[case::vendor(&["vendor"])]
    #[case::sync(&["sync", "--offline"])]
    fn configured_output_inside_a_library_is_not_a_source(#[case] args: &[&str]) {
        let project = project(
            "[dependencies]\n'@acme/kit' = { path = 'kit' }\n[vendor]\ndir = 'kit/public'\n",
        )
        .unwrap();
        let root = project.path();
        copy_dir_all(&fixture("sync-kit"), &root.join("kit")).unwrap();
        let run = || sofi_in(root, args).unwrap();
        let first = run();
        assert!(first.status.success(), "{}", stderr(&first));
        let second = run();
        assert!(second.status.success(), "{}", stderr(&second));
        let output = root.join("kit/public/@acme/kit@1.0.0");
        assert!(output.join("dist/button.js").is_file());
        assert!(!output.join("public").exists());
    }

    fn asset_package(dir: &Path, name: &str) -> io::Result<()> {
        let metadata =
            serde_json::json!({"name": name, "version": "1.0.0", "customElements": "c.json"});
        std::fs::create_dir(dir)?;
        std::fs::write(dir.join("package.json"), metadata.to_string())?;
        std::fs::write(dir.join("asset.css"), name)
    }

    #[rstest]
    #[case::modules(&["vendor", "out", "--used"])]
    #[case::bundle(&["vendor", "out", "--used", "--bundle"])]
    fn used_vendor_rejects_case_colliding_assets_before_writing(#[case] args: &[&str]) {
        let project = project(
            "[dependencies]\nui = { path = 'one', assets = ['asset.css'] }\nUI = { path = 'two', assets = ['asset.css'] }\n",
        )
        .unwrap();
        let root = project.path();
        asset_package(&root.join("one"), "ui").unwrap();
        asset_package(&root.join("two"), "UI").unwrap();
        let output = sofi_in(root, args).unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("SOFI0808"), "{}", stderr(&output));
        assert!(!root.join("out").exists());
    }

    #[test]
    fn vendor_refuses_a_library_version_that_leaves_the_directory() {
        let project = project_with_library(
            r#"{ "name": "ui", "version": "1/../../escaped", "customElements": "c.json" }"#,
        )
        .unwrap();

        let output = vendor(project.path(), "out").unwrap();

        assert!(!output.status.success());
        assert!(stderr(&output).contains("package.json"), "{}", stderr(&output));
        assert!(!project.path().join("escaped").exists());
    }

    #[cfg(unix)]
    #[test]
    fn vendor_fails_on_a_source_file_it_cannot_read() {
        let project = project_with_library(
            r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();
        let file = project.path().join("ui/index.js");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();

        let output = vendor(project.path(), "out").unwrap();

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!output.status.success(), "{}", stderr(&output));
        assert!(stderr(&output).contains("index.js"), "{}", stderr(&output));
    }
}
