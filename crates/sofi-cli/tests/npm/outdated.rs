//! `sofi outdated` on the built binary against a local registry: each entry
//! against the newest version, in both formats, and nothing written.

use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::MiniRegistry;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The icons pinned behind their newest version, the kit at its newest.
const CONFIG: &str = "[dependencies]
\"@acme/icons\" = { version = \"^1\", output = \"icons.rs\" }
\"@acme/ui-kit\" = { version = \"^1\", output = \"kit.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.0.0\", integrity = \"sha512-i\" }
\"@acme/ui-kit\" = { version = \"1.1.0\", integrity = \"sha512-k\" }
";

/// A project with `config` as its `sofi.toml` and `registry` as its registry.
fn project(registry: &MiniRegistry, config: &str) -> TestResult<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join(".npmrc"), format!("registry={}\n", registry.url))?;
    std::fs::write(dir.path().join("sofi.toml"), config)?;
    Ok(dir)
}

/// `sofi outdated <args>` in `dir` with an empty home.
fn outdated(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("outdated")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

fn lines(bytes: &[u8]) -> TestResult<Vec<String>> {
    Ok(std::str::from_utf8(bytes)?.lines().map(str::to_owned).collect())
}

#[test]
fn each_entry_is_told_against_the_newest_version_and_the_file_is_untouched() -> TestResult {
    // given the icons pinned behind their newest version
    let registry = MiniRegistry::start(None)?;
    let dir = project(&registry, CONFIG)?;

    // when outdated runs, in text and in JSON
    let text = outdated(dir.path(), &[])?;
    let json = outdated(dir.path(), &["--format", "json"])?;

    // then the icons are behind, the kit is current, and nothing is written
    assert!(text.status.success(), "{:?}", std::str::from_utf8(&text.stderr));
    assert_eq!(
        lines(&text.stdout)?,
        ["@acme/icons 1.0.0 -> 1.2.0", "@acme/ui-kit 1.1.0 up to date"]
    );
    assert_eq!(
        lines(&json.stdout)?,
        [
            r#"{"kind":"outdated","name":"@acme/icons","pinned":"1.0.0","newest":"1.2.0"}"#,
            r#"{"kind":"current","name":"@acme/ui-kit","pinned":"1.1.0","newest":"1.1.0"}"#,
        ]
    );
    assert_eq!(std::fs::read_to_string(dir.path().join("sofi.toml"))?, CONFIG);
    Ok(())
}

#[test]
fn a_config_without_registry_entries_fails_and_says_how_to_add_one() -> TestResult {
    // given a config whose only entry is a folder
    let registry = MiniRegistry::start(None)?;
    let dir = project(&registry, "[dependencies]\nui = { path = \"ui\", output = \"ui.rs\" }\n")?;

    // when outdated runs
    let output = outdated(dir.path(), &[])?;

    // then it fails with the cause and the help
    let said = String::from_utf8(output.stderr)?;
    assert_eq!(output.status.code(), Some(2), "{said}");
    assert!(said.contains("cannot say what is outdated"), "{said}");
    assert!(said.contains("has no registry entries under [dependencies]"), "{said}");
    assert!(said.contains("help: run sofi add <package> to add a library"), "{said}");
    Ok(())
}
