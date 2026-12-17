//! Run the README example and the tests shipped by `sofi new`.

#[cfg(test)]
mod tests {
    use std::{fs, io, path::Path, process::Command};

    fn readme_test() -> String {
        let mut blocks = include_str!("../../../README.md").split("```rust\n").skip(1);
        let example = blocks.next().expect("missing Rust example in README");
        assert!(blocks.next().is_none(), "expected one Rust example");
        let (source, _) = example.split_once("```").expect("unclosed Rust example");
        format!(
            "{source}
#[tokio::test]
async fn readme_example() {{
    let _: maud::Markup = notice().await;
}}
"
        )
    }

    fn run(command: &mut Command) -> io::Result<()> {
        let status = command.status()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| io::Error::other(format!("{command:?} failed: {status}")))
    }

    #[test]
    #[ignore = "just test-consumer prepares the offline dependency cache"]
    fn generated_starter() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let project = parent.path().join("starter-demo");
        run(Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["new", "starter-demo"])
            .current_dir(parent.path()))?;

        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize()?;
        fs::copy(workspace.join("Cargo.lock"), project.join("Cargo.lock"))?;

        // Resolve the pinned runner from this workspace, not the generated app.
        let sofi = workspace.join("crates/sofi");
        let path = toml_edit::Value::from(sofi.to_str().expect("UTF-8 checkout path"));
        let mut nextest = Command::new(env!("CARGO"));
        nextest
            .current_dir(&workspace)
            .args(["bin", "cargo-nextest", "run", "--offline", "--no-tests=fail"])
            .arg("--manifest-path")
            .arg(project.join("Cargo.toml"))
            .arg("--config")
            .arg(format!("patch.crates-io.sofi.path={path}"))
            .env("CARGO_TARGET_DIR", workspace.join("target/starter-consumer"));

        // The README test must not mask a starter that ships no tests.
        run(&mut nextest)?;
        fs::create_dir_all(project.join("tests"))?;
        fs::write(project.join("tests/readme.rs"), readme_test())?;
        run(nextest.args(["--test", "readme"]))
    }
}
