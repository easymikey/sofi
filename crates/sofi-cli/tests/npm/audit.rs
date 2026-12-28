use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{MiniRegistry, TestResult};

/// The kit with the icons and lit it pulls in, all pinned.
const KIT: &str = "[dependencies]
\"@acme/ui-kit\" = { version = \"^1\", output = \"kit.rs\" }

[pins]
\"@acme/icons\" = { version = \"1.2.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
\"@acme/ui-kit\" = { version = \"1.1.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.3.1\", integrity = \"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";

/// The icons alone, which have no advisory.
const ICONS: &str = "[dependencies]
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
    use rstest::rstest;

    use crate::{
        npm::audit::{ICONS, KIT, audit, lines, project},
        support::MiniRegistry,
    };

    #[rstest]
    #[case::an_advisory_of_a_pinned_package_is_a_line_and_exit_status_1(
        KIT,
        1,
        &["lit 3.3.1: GHSA-lit1 prototype pollution (sofi explain SOFI0411)"],
        &[r#"{"kind":"advisory","name":"lit","version":"3.3.1","id":"GHSA-lit1","title":"prototype pollution","code":"SOFI0411","help":"Read the advisory and update the affected dependency to a verified fixed version."}"#]
    )]
    #[case::packages_without_advisories_are_clean_and_silent(ICONS, 0, &[], &[])]
    fn audit_tells_the_advisories_in_text_and_json_and_writes_nothing(
        #[case] config: &str,
        #[case] code: i32,
        #[case] text_lines: &[&str],
        #[case] json_lines: &[&str],
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let dir = project(&registry, config).unwrap();

        let text = audit(dir.path(), &[]).unwrap();
        let json = audit(dir.path(), &["--format", "json"]).unwrap();

        assert_eq!(
            (text.status.code(), lines(&text.stdout).unwrap(), lines(&json.stdout).unwrap()),
            (
                Some(code),
                text_lines.iter().map(|line| (*line).to_owned()).collect(),
                json_lines.iter().map(|line| (*line).to_owned()).collect()
            ),
            "{:?}",
            std::str::from_utf8(&text.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("sofi.toml")).unwrap(),
            format!("registry = {:?}\n{config}", registry.url)
        );
    }

    #[test]
    fn audit_binds_each_warning_to_its_pin_and_preserves_registry_order() {
        let registry = MiniRegistry::with_advisories(
            None,
            r#"{
            "lit":[{"url":"a/3","title":"last package"}],
            "@acme/icons":[{"url":"a/2","title":"first\n warning"},{"url":"a/1","title":"second"}]
        }"#,
        )
        .unwrap();
        let dir = project(&registry, KIT).unwrap();
        let output = audit(dir.path(), &[]).unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            lines(&output.stdout).unwrap(),
            [
                "@acme/icons 1.2.0: 2 first warning (sofi explain SOFI0411)",
                "@acme/icons 1.2.0: 1 second (sofi explain SOFI0411)",
                "lit 3.3.1: 3 last package (sofi explain SOFI0411)",
            ]
        );
    }

    #[rstest]
    #[case::invalid_json("{")]
    #[case::top_level_array("[]")]
    #[case::null_records(r#"{"@acme/icons":null}"#)]
    #[case::invalid_unrequested_package(r#"{"other":{}}"#)]
    #[case::partial_records(r#"{"@acme/icons":[{"url":"a/1","title":"valid"},{}]}"#)]
    #[case::wrong_title_type(r#"{"@acme/icons":[{"url":"a/1","title":1}]}"#)]
    #[case::empty_id(r#"{"@acme/icons":[{"url":"a/","title":"two words"}]}"#)]
    #[case::blank_title(r#"{"@acme/icons":[{"url":"a/1","title":" "}]}"#)]
    fn malformed_bulk_advisories_are_a_lookup_error(#[case] body: &'static str) {
        let registry = MiniRegistry::with_advisories(None, body).unwrap();
        let dir = project(&registry, ICONS).unwrap();
        let output = audit(dir.path(), &[]).unwrap();
        let stderr = std::str::from_utf8(&output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert_eq!(output.stdout.as_slice(), b"");
        assert!(stderr.contains("the advisories of"), "{stderr}");
    }
}
