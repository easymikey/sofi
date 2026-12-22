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

    #[test]
    fn a_path_dependency_generates_what_its_manifest_generates() {
        // given a library directory and a config naming it as a dependency
        let library = ui_kit();
        let pin = lit_pin().unwrap();
        let by_flag = tempfile::tempdir().unwrap();
        let by_config = project(&format!(
            "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {:?}, backend = \"maud\", output = \"src/ui.rs\" }}\n{pin}",
            library.display()
        )).unwrap();
        cache_lit(by_config.path()).unwrap();
        cache_lit(by_flag.path()).unwrap();

        // when sofi gen runs with the config, and with the manifest as a flag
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

        // then both write the same file
        assert!(configured.status.success(), "{}", stderr(&configured));
        assert!(flagged.status.success(), "{}", stderr(&flagged));
        // but for the import map, which names the pins and not the lock's tree
        assert_eq!(body(by_config.path()), body(by_flag.path()));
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
        // given a path library without a lock that depends on a cached, pinned lit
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

        // when sofi vendor runs
        let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["vendor", "out", "--cache"])
            .arg(project.path().join("cache"))
            .current_dir(project.path())
            .output()
            .unwrap();

        // then the library and the pinned package are copied side by side
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(project.path().join("out/@acme/ui@1.0.0/index.js").is_file());
        assert!(project.path().join("out/lit@3.3.1/index.js").is_file());
    }

    #[test]
    fn vendor_copies_a_library_of_thousands_of_files() {
        // given a path library of 3000 one-byte files
        let project = project_with_library(
            r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();
        (0..3000)
            .try_for_each(|n| std::fs::write(project.path().join(format!("ui/f{n}.js")), "x"))
            .unwrap();

        // when sofi vendor runs
        let output = vendor(project.path(), "out").unwrap();

        // then it succeeds and copies them all
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(project.path().join("out/ui@1.0.0/f2999.js").is_file());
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
        // given a path library that lists its icons directory as assets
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

        // when sofi vendor runs
        let output = vendor(project.path(), "out").unwrap();

        // then the icons are copied under the library, and other svg files are not
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(project.path().join("out/ui@1.0.0/icons/sub/a.svg").is_file());
        assert!(!project.path().join("out/ui@1.0.0/other.svg").exists());
    }

    #[test]
    fn vendor_refuses_an_asset_the_library_lacks() {
        // given a path library that lists a directory it does not have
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

        // when sofi vendor runs
        let output = vendor(project.path(), "out").unwrap();

        // then it fails naming the entry and the path
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("ui lists the asset icons and the package has no such file"),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn vendor_refuses_a_pin_the_cache_lacks() {
        // given a pinned lit that was never fetched
        let project = project(&format!("[dependencies]\n{}", lit_pin().unwrap())).unwrap();

        // when sofi vendor runs
        let output = vendor(project.path(), "out").unwrap();

        // then it fails and says to fetch
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("  × lit@3.3.1 is not in the cache\n  help: run sofi fetch"),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn vendor_into_the_path_library_leaves_its_own_output_out() {
        // given a path library whose demo serves from a directory inside it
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

        // when sofi vendor runs into it twice
        vendor(project.path(), "ui/public").unwrap();
        let second = vendor(project.path(), "ui/public").unwrap();

        // then the second run writes nothing and nothing nests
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
        // given a library whose version climbs out of the vendor directory
        let project = project_with_library(
            r#"{ "name": "ui", "version": "1/../../escaped", "customElements": "c.json" }"#,
        )
        .unwrap();

        // when sofi vendor runs
        let output = vendor(project.path(), "out").unwrap();

        // then it fails naming the package.json and writes nothing outside out
        assert!(!output.status.success());
        assert!(stderr(&output).contains("package.json"), "{}", stderr(&output));
        assert!(!project.path().join("escaped").exists());
    }

    #[cfg(unix)]
    #[test]
    fn vendor_fails_on_a_source_file_it_cannot_read() {
        // given a library file without read permission
        let project = project_with_library(
            r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
        )
        .unwrap();
        let file = project.path().join("ui/index.js");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();

        // when sofi vendor runs
        let output = vendor(project.path(), "out").unwrap();

        // then it fails instead of reporting success
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!output.status.success(), "{}", stderr(&output));
        assert!(stderr(&output).contains("index.js"), "{}", stderr(&output));
    }
}
