//! `sofi prune` on the built binary against a local registry: the pins no
//! entry needs go, the rest of the file stays, and `--dry-run` writes nothing.

use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::MiniRegistry;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The icons alone, with a pin of lit that nothing needs.
const STALE: &str = "[dependencies]
\"@acme/icons\" = { version = \"^1\", output = \"icons.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.2.0\", integrity = \"sha512-aQ==\" }
lit = { version = \"3.3.1\", integrity = \"sha512-bA==\" }
";

/// The icons alone, with their own pin only.
const TIDY: &str = "[dependencies]
\"@acme/icons\" = { version = \"^1\", output = \"icons.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.2.0\", integrity = \"sha512-aQ==\" }
";

/// A project with `config` as its `sofi.toml` and `registry` as its registry.
fn project(registry: &MiniRegistry, config: &str) -> TestResult<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join(".npmrc"), format!("registry={}\n", registry.url))?;
    std::fs::write(dir.path().join("sofi.toml"), config)?;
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
    use super::*;

    #[test]
    fn a_pin_nothing_needs_is_dropped_and_the_rest_of_the_file_stays() {
        // given the icons with a stale pin of lit
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, STALE).unwrap();

        // when prune runs
        let output = prune(dir.path(), &[]).unwrap();

        // then the pin is told and gone, and the icons keep their pin as written
        assert_eq!(output.status.code(), Some(0), "{:?}", std::str::from_utf8(&output.stderr));
        assert_eq!(std::str::from_utf8(&output.stdout).unwrap(), "- lit 3.3.1\n");
        assert_eq!(std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(), TIDY);
    }

    #[test]
    fn a_dry_run_tells_the_pin_and_writes_nothing() {
        // given the same project
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, STALE).unwrap();

        // when prune runs with --dry-run in JSON
        let output = prune(dir.path(), &["--dry-run", "--format", "json"]).unwrap();

        // then the file is as it was
        assert_eq!(output.status.code(), Some(0), "{:?}", std::str::from_utf8(&output.stderr));
        assert!(
            std::str::from_utf8(&output.stdout)
                .unwrap()
                .contains(r#"{"kind":"pruned","name":"lit","version":"3.3.1"}"#)
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(), STALE);
    }

    #[test]
    fn pins_that_are_all_needed_are_an_error() {
        // given the icons with their own pin only
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, TIDY).unwrap();

        // when prune runs
        let output = prune(dir.path(), &[]).unwrap();

        // then it fails with the way to free one
        let text = std::str::from_utf8(&output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains("every pin of sofi.toml is needed by an entry"), "{text}");
        assert_eq!(std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(), TIDY);
    }
}
