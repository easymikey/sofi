//! `sofi init` on the built binary without a terminal: the flags answer the
//! questions and the run is `sofi add`; what the questions ask is tested next
//! to them in `src/dependencies/init.rs`, on clacky's scripted terminal.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use crate::support::{KIT, MiniRegistry};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// `sofi <command> <args>` in `dir` with the cache `dir/cache`, an empty home
/// and no terminal on stdin.
fn sofi(dir: &Path, command: &str, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg(command)
        .args(args)
        .arg("--cache")
        .arg(dir.join("cache"))
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .stdin(Stdio::null())
        .output()
}

/// A project whose `.npmrc` says `npmrc`.
fn project(npmrc: &str) -> TestResult<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(tmp.path().join(".npmrc"), npmrc)?;
    Ok(tmp)
}

fn ui_kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ui-kit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_with_every_flag_and_no_terminal_does_what_sofi_add_does() {
        // given two projects routed to a registry that has the kit
        let registry = MiniRegistry::start(None).unwrap();
        let npmrc = format!("registry={}\n", registry.url);
        let (by_add, by_init) = (project(&npmrc).unwrap(), project(&npmrc).unwrap());
        let flags = [KIT, "--backend", "maud", "--output", "src/kit.rs"];

        // when one runs sofi add and the other sofi init with the same flags
        let added = sofi(by_add.path(), "add", &flags).unwrap();
        let initialised =
            sofi(by_init.path(), "init", &[&flags[..], &["--commit"]].concat()).unwrap();

        // then sofi.toml is the same, and init says what add says, then where the
        // import map comes from
        assert!(added.status.success(), "{}", stderr(&added));
        assert!(initialised.status.success(), "{}", stderr(&initialised));
        assert_eq!(
            std::fs::read_to_string(by_init.path().join("sofi.toml")).unwrap(),
            std::fs::read_to_string(by_add.path().join("sofi.toml")).unwrap()
        );
        assert_eq!(
            stdout(&initialised),
            format!(
                "{}Run `sofi gen` to write src/kit.rs.\n\
                 Put `importmap_markup()` in the page head, before the module scripts.\n\
                 Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.\n",
                stdout(&added)
            )
        );
    }

    #[test]
    fn init_refuses_a_build_script_for_a_registry_package() {
        // given a project routed to a registry that has the kit
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();

        // when init is asked to generate the kit from build.rs
        let output = sofi(project.path(), "init", &[KIT, "--build-rs"]).unwrap();

        // then it says how to commit the code instead, and writes nothing
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(
            stderr(&output),
            format!(
                "  × build.rs can only generate from a library folder\n  help: run sofi init {KIT} --commit\n"
            )
        );
        assert!(!project.path().join("sofi.toml").exists());
        assert!(!project.path().join("build.rs").exists());
    }

    #[test]
    fn init_without_a_package_and_without_a_terminal_says_what_to_run() {
        // given an empty project
        let project = project("").unwrap();

        // when init runs with nothing to ask and nothing to answer
        let output = sofi(project.path(), "init", &[]).unwrap();

        // then it fails naming the way out, and writes no sofi.toml
        assert_eq!(output.status.code(), Some(2));
        let said = stderr(&output);
        assert!(said.contains("`Package name` needs an answer and there is no terminal"), "{said}");
        assert!(said.contains("help: answer it with a flag, or run in a terminal"), "{said}");
        assert!(!project.path().join("sofi.toml").exists());
    }

    #[test]
    fn init_adds_a_library_folder_and_writes_the_build_script() {
        // given a project with a sofi.toml and no build.rs, and the ui-kit folder
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        std::fs::write(project.path().join("sofi.toml"), "# mine\n[dependencies]\n").unwrap();
        let library = ui_kit().display().to_string();

        // when init adds the folder for use from build.rs
        let output =
            sofi(project.path(), "init", &[&library, "--backend", "maud", "--build-rs"]).unwrap();

        // then sofi.toml keeps its comment and gets the entry, and build.rs calls
        // the maud port on the library's manifest
        assert!(output.status.success(), "{}", stderr(&output));
        let config = std::fs::read_to_string(project.path().join("sofi.toml")).unwrap();
        assert!(config.starts_with("# mine\n"), "{config}");
        assert!(config.contains("@sofi-fixtures/ui-kit"), "{config}");
        assert_eq!(
            std::fs::read_to_string(project.path().join("build.rs")).unwrap(),
            format!(
                "fn main() -> Result<(), sofi::Errors> {{\n    sofi::maud::build({:?})\n}}\n",
                format!("{library}/dist/custom-elements.json")
            )
        );
        assert!(stdout(&output).contains("wrote build.rs"), "{}", stdout(&output));
        assert!(
            stdout(&output).contains(r#"include!(concat!(env!("OUT_DIR"), "/elements.rs"));"#),
            "{}",
            stdout(&output)
        );
    }

    #[test]
    fn init_prints_the_lines_for_a_build_script_that_exists() {
        // given a project that has a build.rs
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        std::fs::write(project.path().join("build.rs"), "fn main() {}\n").unwrap();
        let library = ui_kit().display().to_string();

        // when init adds the ui-kit folder for use from build.rs
        let output = sofi(project.path(), "init", &[&library, "--build-rs"]).unwrap();

        // then build.rs is left alone and the lines to add are printed
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(
            std::fs::read_to_string(project.path().join("build.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert!(stdout(&output).contains("sofi::html::build("), "{}", stdout(&output));
    }
}
