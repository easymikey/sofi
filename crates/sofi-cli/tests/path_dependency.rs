//! A library on disk named in `[dependencies]` generates what its manifest
//! given as a flag generates.
#![expect(clippy::disallowed_methods, reason = "tests check what the binary wrote on disk")]

mod support;

use sofi_core::package::Integrity;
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

/// A cache in `dir` holding lit 3.3.1, which the ui-kit fixture depends on,
/// and the directory it is in.
fn cache_lit(dir: &Path) -> TestResult<PathBuf> {
    let integrity = support::tarball_integrity("lit/lit-3.3.1.tgz")?.parse::<Integrity>()?;
    let package = dir.join("cache/npm").join(integrity.cache_path());
    std::fs::create_dir_all(&package)?;
    std::fs::write(package.join("package.json"), r#"{ "name": "lit" }"#)?;
    Ok(package)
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

/// `sofi vendor` into `dir` from the project `project`.
fn vendor(project: &Path, dir: &str) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(["vendor", dir, "--cache"])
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
    use super::*;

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

    #[test]
    fn a_library_dependency_without_a_pin_says_how_to_pin_it() {
        // given a path library that depends on lit and a config without pins
        let library = ui_kit();
        let project = project(&format!(
            "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {library:?}, output = \"src/ui.rs\" }}\n"
        )).unwrap();

        // when sofi gen runs
        let output = gen_in(project.path(), &[]).unwrap();

        // then the problem names lit and the command that pins it
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains("× lit has no pin in [pins]"), "{text}");
        assert!(text.contains("  help: run sofi update"), "{text}");
        assert!(!project.path().join("src/ui.rs").exists());
    }

    #[test]
    fn a_dependency_key_must_be_the_package_name() {
        // given a key that is not the name in the library's package.json
        let library = ui_kit();
        let project = project(&format!(
            "[dependencies]\n\"@acme/ui\" = {{ path = {library:?}, output = \"src/ui.rs\" }}\n"
        ))
        .unwrap();

        // when sofi gen runs
        let output = gen_in(project.path(), &[]).unwrap();

        // then the problem names the key and the package.json name
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains("@acme/ui") && text.contains("@sofi-fixtures/ui-kit"), "{text}");
        assert!(!project.path().join("src/ui.rs").exists());
    }

    #[test]
    fn a_library_without_custom_elements_is_a_problem() {
        // given a library whose package.json has no customElements field
        let project =
            project("[dependencies]\n\"@acme/ui\" = { path = \"ui\", output = \"src/ui.rs\" }\n")
                .unwrap();
        std::fs::create_dir(project.path().join("ui")).unwrap();
        std::fs::write(project.path().join("ui/package.json"), r#"{ "name": "@acme/ui" }"#)
            .unwrap();

        // when sofi gen runs
        let output = gen_in(project.path(), &[]).unwrap();

        // then the problem names the package.json
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains("customElements") && text.contains("package.json"), "{text}");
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
        assert!(String::from_utf8(second.stdout).unwrap().contains("0 files written"));
        assert!(!project.path().join("ui/public/@acme/ui@1.0.0/public").exists());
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
        use std::os::unix::fs::PermissionsExt;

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
