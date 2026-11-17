//! `sofi audit` on the built binary against a local registry: an advisory is a
//! line and exit status 1, none is silence, in both formats.

use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::MiniRegistry;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The kit with the icons and lit it pulls in, all pinned.
const KIT: &str = "[dependencies]
\"@acme/ui-kit\" = { version = \"^1\", output = \"kit.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.2.0\", integrity = \"sha512-aQ==\" }
\"@acme/ui-kit\" = { version = \"1.1.0\", integrity = \"sha512-aw==\" }
lit = { version = \"3.3.1\", integrity = \"sha512-bA==\" }
";

/// The icons alone, which have no advisory.
const ICONS: &str = "[dependencies]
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

/// `sofi audit <args>` in `dir` with an empty home.
fn audit(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("audit")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

fn lines(bytes: &[u8]) -> TestResult<Vec<String>> {
    Ok(std::str::from_utf8(bytes)?.lines().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_advisory_of_a_pinned_package_is_a_line_and_exit_status_1() {
        // given the kit, whose lit the registry warns of
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, KIT).unwrap();

        // when audit runs, in text and in JSON
        let text = audit(dir.path(), &[]).unwrap();
        let json = audit(dir.path(), &["--format", "json"]).unwrap();

        // then the advisory is told once, the run is drift, and nothing is written
        assert_eq!(text.status.code(), Some(1), "{:?}", std::str::from_utf8(&text.stderr));
        assert_eq!(lines(&text.stdout).unwrap(), ["lit 3.3.1: GHSA-lit1 prototype pollution"]);
        assert_eq!(
            lines(&json.stdout).unwrap(),
            [
                r#"{"kind":"advisory","name":"lit","version":"3.3.1","id":"GHSA-lit1","title":"prototype pollution"}"#
            ]
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(), KIT);
    }

    #[test]
    fn packages_without_advisories_are_clean_and_silent() {
        // given the icons alone
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, ICONS).unwrap();

        // when audit runs
        let output = audit(dir.path(), &[]).unwrap();

        // then it succeeds and says nothing
        assert_eq!(output.status.code(), Some(0), "{:?}", std::str::from_utf8(&output.stderr));
        assert_eq!(lines(&output.stdout).unwrap(), [""; 0]);
    }
}
