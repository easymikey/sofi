//! A library on disk named in `[dependencies]` generates what its manifest
//! given as a flag generates.
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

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
    Ok(())
}

const LIT_PIN: &str =
    "\n[pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-x\" }\n";

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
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
    let by_flag = tempfile::tempdir()?;
    let by_config = project(&format!(
        "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {:?}, backend = \"maud\", output = \"src/ui.rs\" }}\n{LIT_PIN}",
        library.display()
    ))?;
    cache_lit(by_config.path())?;
    cache_lit(by_flag.path())?;

    // when sofi gen runs with the config, and with the manifest as a flag
    let configured = gen_in(by_config.path(), &[])?;
    let flagged = gen_in(
        by_flag.path(),
        &[
            library
                .join("dist/custom-elements.json")
                .to_str()
                .unwrap_or_default(),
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
fn a_library_dependency_without_a_pin_says_to_add_it() -> TestResult {
    // given a path library that depends on lit and a config without pins
    let library = ui_kit();
    let project = project(&format!(
        "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {library:?}, output = \"src/ui.rs\" }}\n"
    ))?;

    // when sofi gen runs
    let output = gen_in(project.path(), &[])?;

    // then the problem names lit and the commands that pin it
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("lit") && text.contains("sofi add"), "{text}");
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
    assert!(
        text.contains("@acme/ui") && text.contains("@sofi-fixtures/ui-kit"),
        "{text}"
    );
    assert!(!project.path().join("src/ui.rs").exists());
    Ok(())
}

#[test]
fn a_library_without_custom_elements_is_a_problem() -> TestResult {
    // given a library whose package.json has no customElements field
    let project = project(
        "[dependencies]\n\"@acme/ui\" = { path = \"ui\", output = \"src/ui.rs\" }\n",
    )?;
    std::fs::create_dir(project.path().join("ui"))?;
    std::fs::write(
        project.path().join("ui/package.json"),
        r#"{ "name": "@acme/ui" }"#,
    )?;

    // when sofi gen runs
    let output = gen_in(project.path(), &[])?;

    // then the problem names the package.json
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(
        text.contains("customElements") && text.contains("package.json"),
        "{text}"
    );
    Ok(())
}

#[test]
fn assets_copies_the_path_library_and_its_pinned_packages() -> TestResult {
    // given a path library without a lock that depends on a cached, pinned lit
    let project = project(&format!(
        "[dependencies]\n\"@acme/ui\" = {{ path = \"ui\", output = \"src/ui.rs\" }}\n{LIT_PIN}"
    ))?;
    std::fs::create_dir(project.path().join("ui"))?;
    std::fs::write(
        project.path().join("ui/package.json"),
        r#"{ "name": "@acme/ui", "version": "1.0.0", "customElements": "c.json", "dependencies": { "lit": "3.3.1" } }"#,
    )?;
    std::fs::write(project.path().join("ui/index.js"), "export {}")?;
    cache_lit(project.path())?;
    std::fs::write(
        project.path().join("cache/npm/lit@3.3.1/index.js"),
        "export {}",
    )?;

    // when sofi assets runs
    let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(["assets", "out", "--cache"])
        .arg(project.path().join("cache"))
        .current_dir(project.path())
        .output()?;

    // then the library and the pinned package are copied side by side
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(project.path().join("out/@acme/ui@1.0.0/index.js").is_file());
    assert!(project.path().join("out/lit@3.3.1/index.js").is_file());
    Ok(())
}
