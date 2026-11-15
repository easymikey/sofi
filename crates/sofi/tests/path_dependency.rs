//! A library on disk named in `[dependencies]` generates what its manifest
//! given as a flag generates.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

mod support;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn ui_kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ui-kit")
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

/// A cache in `dir` holding lit 3.3.1, which the ui-kit fixture depends on.
fn cache_lit(dir: &Path) -> TestResult {
    let package = dir.join("cache/npm/lit@3.3.1");
    std::fs::create_dir_all(&package)?;
    std::fs::write(package.join("package.json"), r#"{ "name": "lit" }"#)?;
    std::fs::write(
        package.join(".sofi-integrity"),
        support::tarball_integrity("lit/lit-3.3.1.tgz")?,
    )?;
    Ok(())
}

fn lit_pin() -> io::Result<String> {
    let integrity = support::tarball_integrity("lit/lit-3.3.1.tgz")?;
    Ok(format!("\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{integrity}\" }}\n"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// A project in a temporary directory whose `sofi.toml` is `config`.
fn project(config: &str) -> TestResult<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(tmp.path().join("sofi.toml"), config)?;
    Ok(tmp)
}

#[test]
fn a_path_dependency_generates_what_its_manifest_generates() -> TestResult {
    // given a library directory and a config naming it as a dependency
    let library = ui_kit();
    let pin = lit_pin()?;
    let by_flag = tempfile::tempdir()?;
    let by_config = project(&format!(
        "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {:?}, backend = \"maud\", output = \"src/ui.rs\" }}\n{pin}",
        library.display()
    ))?;
    cache_lit(by_config.path())?;
    cache_lit(by_flag.path())?;

    // when sofi gen runs with the config, and with the manifest as a flag
    let configured = gen_in(by_config.path(), &[])?;
    let flagged = gen_in(
        by_flag.path(),
        &[
            library.join("dist/custom-elements.json").to_str().unwrap_or_default(),
            "-o",
            "src/ui.rs",
            "--backend",
            "maud",
        ],
    )?;

    // then both write the same file
    assert!(configured.status.success(), "{}", stderr(&configured));
    assert!(flagged.status.success(), "{}", stderr(&flagged));
    // but for the import map, which names the pins and not the lock's tree
    let body = |dir: &Path| -> TestResult<Vec<String>> {
        Ok(std::fs::read_to_string(dir.join("src/ui.rs"))?
            .lines()
            .filter(|line| !line.starts_with("pub const IMPORT_MAP"))
            .map(str::to_owned)
            .collect())
    };
    assert_eq!(body(by_config.path())?, body(by_flag.path())?);
    Ok(())
}

#[test]
fn a_library_dependency_without_a_pin_says_how_to_pin_it() -> TestResult {
    // given a path library that depends on lit and a config without pins
    let library = ui_kit();
    let project = project(&format!(
        "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {library:?}, output = \"src/ui.rs\" }}\n"
    ))?;

    // when sofi gen runs
    let output = gen_in(project.path(), &[])?;

    // then the problem names lit and the command that pins it
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("  cause: lit has no pin in [pins]"), "{text}");
    assert!(text.contains("  help: run sofi update"), "{text}");
    assert!(!project.path().join("src/ui.rs").exists());
    Ok(())
}

#[test]
fn a_dependency_key_must_be_the_package_name() -> TestResult {
    // given a key that is not the name in the library's package.json
    let library = ui_kit();
    let project = project(&format!(
        "[dependencies]\n\"@acme/ui\" = {{ path = {library:?}, output = \"src/ui.rs\" }}\n"
    ))?;

    // when sofi gen runs
    let output = gen_in(project.path(), &[])?;

    // then the problem names the key and the package.json name
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("@acme/ui") && text.contains("@sofi-fixtures/ui-kit"), "{text}");
    assert!(!project.path().join("src/ui.rs").exists());
    Ok(())
}

#[test]
fn a_library_without_custom_elements_is_a_problem() -> TestResult {
    // given a library whose package.json has no customElements field
    let project =
        project("[dependencies]\n\"@acme/ui\" = { path = \"ui\", output = \"src/ui.rs\" }\n")?;
    std::fs::create_dir(project.path().join("ui"))?;
    std::fs::write(project.path().join("ui/package.json"), r#"{ "name": "@acme/ui" }"#)?;

    // when sofi gen runs
    let output = gen_in(project.path(), &[])?;

    // then the problem names the package.json
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("customElements") && text.contains("package.json"), "{text}");
    Ok(())
}

#[test]
fn vendor_copies_the_path_library_and_its_pinned_packages() -> TestResult {
    // given a path library without a lock that depends on a cached, pinned lit
    let pin = lit_pin()?;
    let project = project(&format!(
        "[dependencies]\n\"@acme/ui\" = {{ path = \"ui\", output = \"src/ui.rs\" }}\n{pin}"
    ))?;
    std::fs::create_dir(project.path().join("ui"))?;
    std::fs::write(
        project.path().join("ui/package.json"),
        r#"{ "name": "@acme/ui", "version": "1.0.0", "customElements": "c.json", "dependencies": { "lit": "3.3.1" } }"#,
    )?;
    std::fs::write(project.path().join("ui/index.js"), "export {}")?;
    cache_lit(project.path())?;
    std::fs::write(project.path().join("cache/npm/lit@3.3.1/index.js"), "export {}")?;

    // when sofi vendor runs
    let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(["vendor", "out", "--cache"])
        .arg(project.path().join("cache"))
        .current_dir(project.path())
        .output()?;

    // then the library and the pinned package are copied side by side
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(project.path().join("out/@acme/ui@1.0.0/index.js").is_file());
    assert!(project.path().join("out/lit@3.3.1/index.js").is_file());
    Ok(())
}

/// `sofi vendor` into `dir` from the project `project`.
fn vendor(project: &Path, dir: &str) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(["vendor", dir, "--cache"])
        .arg(project.join("cache"))
        .current_dir(project)
        .output()
}

#[test]
fn vendor_refuses_a_pin_the_cache_lacks() -> TestResult {
    // given a pinned lit that was never fetched
    let project = project(&format!("[dependencies]\n{}", lit_pin()?))?;

    // when sofi vendor runs
    let output = vendor(project.path(), "out")?;

    // then it fails and says to fetch
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("error: lit 3.3.1 is not in the cache\n  help: run sofi fetch"),
        "{}",
        stderr(&output)
    );
    Ok(())
}

#[test]
fn vendor_into_the_path_library_leaves_its_own_output_out() -> TestResult {
    // given a path library whose demo serves from a directory inside it
    let project = project(
        "[dependencies]\n\"@acme/ui\" = { path = \"ui\", output = \"src/ui.rs\" }\n[pins]\n",
    )?;
    std::fs::create_dir(project.path().join("ui"))?;
    std::fs::write(
        project.path().join("ui/package.json"),
        r#"{ "name": "@acme/ui", "version": "1.0.0", "customElements": "c.json" }"#,
    )?;
    std::fs::write(project.path().join("ui/index.js"), "export {}")?;

    // when sofi vendor runs into it twice
    vendor(project.path(), "ui/public")?;
    let second = vendor(project.path(), "ui/public")?;

    // then the second run writes nothing and nothing nests
    assert!(second.status.success(), "{}", stderr(&second));
    assert!(String::from_utf8(second.stdout)?.contains("0 files written"));
    assert!(!project.path().join("ui/public/@acme/ui@1.0.0/public").exists());
    Ok(())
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

#[test]
fn vendor_refuses_a_library_version_that_leaves_the_directory() -> TestResult {
    // given a library whose version climbs out of the vendor directory
    let project = project_with_library(
        r#"{ "name": "ui", "version": "1/../../escaped", "customElements": "c.json" }"#,
    )?;

    // when sofi vendor runs
    let output = vendor(project.path(), "out")?;

    // then it fails naming the package.json and writes nothing outside out
    assert!(!output.status.success());
    assert!(stderr(&output).contains("package.json"), "{}", stderr(&output));
    assert!(!project.path().join("escaped").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn vendor_fails_on_a_source_file_it_cannot_read() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    // given a library file without read permission
    let project = project_with_library(
        r#"{ "name": "ui", "version": "1.0.0", "customElements": "c.json" }"#,
    )?;
    let file = project.path().join("ui/index.js");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000))?;

    // when sofi vendor runs
    let output = vendor(project.path(), "out")?;

    // then it fails instead of reporting success
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644))?;
    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).contains("index.js"), "{}", stderr(&output));
    Ok(())
}
