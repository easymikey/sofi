use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{MiniRegistry, TestResult};

/// The icons alone, with a pin of lit that nothing needs.
const STALE: &str = "[dependencies]
\"@acme/icons\" = { version = \"^1\", output = \"icons.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.2.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.3.1\", integrity = \"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";

/// The icons alone, with their own pin only.
const TIDY: &str = "[dependencies]
\"@acme/icons\" = { version = \"^1\", output = \"icons.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.2.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";

/// A project with `config` as its `sofi.toml` and `registry` as its registry.
fn project(registry: &MiniRegistry, config: &str) -> TestResult<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("sofi.toml"),
        format!("registry = {:?}\n{config}", registry.url),
    )?;
    Ok(dir)
}

/// `sofi prune <args>` in `dir` with an empty home.
fn prune(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("prune")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{
        npm::prune::{STALE, TIDY, project, prune},
        support::MiniRegistry,
    };

    #[rstest]
    #[case::drops_the_pin_and_keeps_the_rest(&[], "- lit 3.3.1\n", TIDY)]
    #[case::dry_run_writes_nothing(
        &["--dry-run", "--format", "json"],
        "{\"kind\":\"would-write\",\"path\":\"sofi.toml\"}\n{\"kind\":\"pruned\",\"name\":\"lit\",\"version\":\"3.3.1\"}\n",
        STALE
    )]
    fn a_pin_nothing_needs_is_told_and_the_file_is_left_as_asked(
        #[case] args: &[&str],
        #[case] expected: &str,
        #[case] file: &str,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, STALE).unwrap();

        let output = prune(dir.path(), args).unwrap();

        assert_eq!(output.status.code(), Some(0), "{:?}", std::str::from_utf8(&output.stderr));
        assert_eq!(std::str::from_utf8(&output.stdout).unwrap(), expected);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(),
            format!("registry = {:?}\n{file}", registry.url)
        );
    }

    #[test]
    fn a_config_in_a_cargo_toml_is_pruned_in_place() {
        let registry = MiniRegistry::start(None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (head, tail) = (
            format!(
                "[package]\nname = \"app\"\n\n[package.metadata.sofi]\nregistry = {:?}\n\n",
                registry.url
            ),
            "\n[profile.release]\nlto = true\n",
        );
        let cargo = |config: &str| format!("{head}{config}{tail}");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            cargo(&STALE.replace('[', "[package.metadata.sofi.")),
        )
        .unwrap();

        let output = prune(dir.path(), &[]).unwrap();

        assert_eq!(output.status.code(), Some(0), "{:?}", std::str::from_utf8(&output.stderr));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Cargo.toml")).unwrap(),
            cargo(&TIDY.replace('[', "[package.metadata.sofi."))
        );
    }

    #[rstest]
    #[case::text(&[], "nothing to prune\n")]
    #[case::dry_run(&["--dry-run"], "nothing to prune\n")]
    #[case::json(&["--format", "json"], "{\"kind\":\"nothing_to_prune\"}\n")]
    fn pins_that_are_all_needed_are_told_and_succeed(
        #[case] args: &[&str],
        #[case] expected: &str,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, TIDY).unwrap();

        let output = prune(dir.path(), args).unwrap();

        assert_eq!(output.status.code(), Some(0), "{:?}", std::str::from_utf8(&output.stderr));
        assert_eq!(std::str::from_utf8(&output.stdout).unwrap(), expected);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(),
            format!("registry = {:?}\n{TIDY}", registry.url)
        );
    }
}
