use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use crate::support::TestResult;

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
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ui-kit")
}

#[cfg(test)]
mod tests {

    use crate::{
        npm::init::{project, sofi, ui_kit},
        support::{KIT, MiniRegistry, stderr, stdout},
    };

    #[test]
    fn init_with_every_flag_and_no_terminal_does_what_sofi_add_does() {
        // given two projects routed to a registry that has the kit
        let registry = MiniRegistry::start(None).unwrap();
        let npmrc = format!("registry={}\n", registry.url);
        let (by_add, by_init) = (project(&npmrc).unwrap(), project(&npmrc).unwrap());
        let flags = [KIT, "--backend", "maud", "--output", "src/kit.rs"];

        // when one runs sofi add and the other sofi init with the same flags
        let added = sofi(by_add.path(), "add", &flags).unwrap();
        let initialised = sofi(by_init.path(), "init", &flags).unwrap();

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
                 Put `import_map_markup()` in the page head, before the module scripts.\n\
                 Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.\n",
                stdout(&added)
            )
        );
    }

    #[test]
    fn init_in_a_project_whose_cargo_toml_holds_the_config_edits_it_and_makes_no_sofi_toml() {
        // given a Cargo.toml with the table of the config
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        let text = "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\n";
        std::fs::write(project.path().join("Cargo.toml"), text).unwrap();

        // when sofi init adds the kit
        let initialised = sofi(project.path(), "init", &[KIT]).unwrap();

        // then the entry is in the Cargo.toml, and no sofi.toml is beside it
        assert!(initialised.status.success(), "{}", stderr(&initialised));
        let edited = std::fs::read_to_string(project.path().join("Cargo.toml")).unwrap();
        assert!(edited.starts_with(text), "{edited}");
        assert!(edited.contains("\"@acme/ui-kit\" = { version = \"^1.1.0\""), "{edited}");
        assert!(!project.path().join("sofi.toml").exists());
    }

    fn build_features(manifest: &toml_edit::DocumentMut) -> Vec<&str> {
        manifest["build-dependencies"]["sofi"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect()
    }

    #[rstest::rstest]
    #[case::html(&[], &["maud", "build"])]
    #[case::already_enabled(&["--backend", "maud"], &["maud", "build"])]
    #[case::new_backend(&["--backend", "askama"], &["maud", "build", "askama"])]
    fn registry_build_scaffold_merges_cargo_metadata_and_existing_build_dependency(
        #[case] flags: &[&str],
        #[case] features: &[&str],
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        let path = project.path().join("Cargo.toml");
        std::fs::write(&path, "[package]\nname='app'\n[package.metadata.sofi.dependencies]\n[build-dependencies.sofi]\npath='../sofi' # keep\nfeatures=['maud']\n").unwrap();
        let args = [&[KIT, "--build-rs"][..], flags].concat();
        let output = sofi(project.path(), "init", &args).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let text = std::fs::read_to_string(path).unwrap();
        let manifest: toml_edit::DocumentMut = text.parse().unwrap();
        assert_eq!(manifest["build-dependencies"]["sofi"]["path"].as_str(), Some("../sofi"));
        assert_eq!(build_features(&manifest), features);
        assert!(text.contains(KIT));
        assert!(text.contains("# keep"));
        assert!(!project.path().join("sofi.toml").exists());
    }

    #[cfg(unix)]
    #[test]
    fn init_refuses_an_occupied_build_script_name_before_editing_config() {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        let target = dir.join("absent");
        let script = dir.join("build.rs");
        std::os::unix::fs::symlink(&target, &script).unwrap();
        std::fs::create_dir(dir.join("kit")).unwrap();
        std::fs::write(
            dir.join("kit/package.json"),
            r#"{"name":"kit","customElements":"elements.json"}"#,
        )
        .unwrap();
        let output = sofi(dir, "init", &["./kit", "--build-rs"]).unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("build.rs changed"), "{}", stderr(&output));
        assert_eq!(std::fs::read_link(script).unwrap(), target);
        assert!(!target.exists());
        assert!(!dir.join("sofi.toml").exists());
    }

    #[test]
    fn init_adds_a_library_folder_and_writes_the_build_script() {
        // given a project with a sofi.toml and no build.rs, and the ui-kit folder
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        std::fs::write(project.path().join("sofi.toml"), "# mine\n[dependencies]\n").unwrap();
        let cargo = project.path().join("Cargo.toml");
        std::fs::write(&cargo, "[package]\nname='app' # preserve me\n").unwrap();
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
            include_str!("../../starter/build.rs")
        );
        let manifest = std::fs::read_to_string(cargo).unwrap();
        assert!(manifest.contains("# preserve me"));
        let parsed: toml_edit::DocumentMut = manifest.parse().unwrap();
        assert_eq!(parsed["build-dependencies"]["sofi"]["version"].as_str(), Some(sofi::VERSION));
        assert_eq!(build_features(&parsed), ["build", "maud"]);
        let transcript = format!("{}{}", stdout(&output), stderr(&output));
        assert!(transcript.contains(r#"default-features = false, features = ["maud-macro"]"#));
        assert!(transcript.contains("`maud` on `sofi` in [build-dependencies]"));
        assert!(transcript.contains("sofi::bind_maud!(crate::ui::lib_sofi_fixtures_ui_kit);"));
        assert_eq!(transcript.matches("wrote build.rs").count(), 1, "{transcript}");
        assert!(
            stdout(&output).contains(r#"include!(concat!(env!("OUT_DIR"), "/ui.rs"));"#),
            "{}",
            stdout(&output)
        );
    }

    #[test]
    fn init_for_a_build_script_writes_an_entry_without_output_that_gen_skips() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        let library = ui_kit().display().to_string();

        let initialised = sofi(project.path(), "init", &[&library, "--build-rs"]).unwrap();
        let generated = sofi(project.path(), "gen", &[]).unwrap();

        assert!(initialised.status.success(), "{}", stderr(&initialised));
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert_eq!(
            std::fs::read_to_string(project.path().join("sofi.toml")).unwrap(),
            format!(
                "[dependencies]\n\"@sofi-fixtures/ui-kit\" = {{ path = {library:?} }}\n\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"sha512-RH8URD15aboikXyE9ua468rbg5v1RSecCMC8sS9rqdFk/PIJjD0MwJU5V4Du8b+5gweSXx9xUKufVofNzxP4vg==\" }}\n"
            )
        );
        assert!(!project.path().join("src").exists());
    }

    #[test]
    fn init_reuses_the_configured_backend_and_existing_build_feature() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        let dir = project.path();
        std::fs::write(dir.join("sofi.toml"), "[build]\nbackend='dioxus'\n[dependencies]\n")
            .unwrap();
        let cargo = dir.join("Cargo.toml");
        std::fs::write(&cargo, "[build-dependencies]\nsofi = { version = '0.5', default-features = false, features = ['build'] }\n").unwrap();
        let library = ui_kit().display().to_string();
        let output = sofi(dir, "init", &[&library, "--build-rs"]).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let manifest: toml_edit::DocumentMut =
            std::fs::read_to_string(cargo).unwrap().parse().unwrap();
        let dep = &manifest["build-dependencies"]["sofi"];
        assert_eq!(dep["version"].as_str(), Some("0.5"));
        assert_eq!(dep["default-features"].as_bool(), Some(false));
        assert_eq!(build_features(&manifest), ["build", "dioxus"]);
    }

    #[rstest::rstest]
    #[case::default_backend(&[], r#"features = ["build"]"#)]
    #[case::explicit_backend(&["--backend", "leptos"], r#"features = ["build", "leptos"]"#)]
    fn init_prints_the_lines_for_a_build_script_that_exists(
        #[case] flags: &[&str],
        #[case] features: &str,
    ) {
        // given a project that has a build.rs
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(&format!("registry={}\n", registry.url)).unwrap();
        std::fs::write(project.path().join("build.rs"), "fn main() {}\n").unwrap();
        let library = ui_kit().display().to_string();

        // when init adds the ui-kit folder for use from build.rs
        let args = [&[library.as_str(), "--build-rs"][..], flags].concat();
        let output = sofi(project.path(), "init", &args).unwrap();

        // then build.rs is left alone and the lines to add are printed
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(
            std::fs::read_to_string(project.path().join("build.rs")).unwrap(),
            "fn main() {}\n"
        );
        let lines = stdout(&output);
        let suggestion = lines.lines().find(|line| line.contains(features)).unwrap();
        assert!(suggestion.contains(sofi::VERSION), "{suggestion}");
        assert!(stdout(&output).contains("sofi::build::sync_used_bundle("), "{}", stdout(&output));
    }
}
