//! Exercise the README example, the generated starter and schema selection.

#[cfg(test)]
mod tests {
    use std::{fs, io, path::Path, process::Command};

    fn readme_example() -> &'static str {
        let readme = include_str!("../../../README.md");
        let (_, example) = readme
            .split_once("<!-- starter-example -->\n```rust\n")
            .expect("missing starter example in README");
        example.split_once("\n```").expect("unclosed starter example").0
    }

    fn run(command: &mut Command) -> io::Result<()> {
        let status = command.status()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| io::Error::other(format!("{command:?} failed: {status}")))
    }

    fn check_schema_selection(project: &Path, workspace: &Path, patch: &str) -> io::Result<()> {
        let manifest = project.join("Cargo.toml");
        let mut doc = fs::read_to_string(&manifest)?
            .parse::<toml_edit::DocumentMut>()
            .map_err(io::Error::other)?;
        let mut check = Command::new(env!("CARGO"));
        check
            .current_dir(workspace)
            .args(["test", "--offline", "--no-run", "--bin", "starter-demo", "--manifest-path"])
            .arg(&manifest)
            .args(["--config", patch, "--color", "never"])
            .env("CARGO_TARGET_DIR", workspace.join("target/starter-consumer"));

        // Isolate schema selection from references to starter-specific types and assets.
        let main = project.join("src/main.rs");
        fs::write(&main, "sofi::ui!(); fn main() {}\n")?;
        doc["package"]["metadata"]["sofi"]["dependencies"]["starter-kit"]
            .as_table_like_mut()
            .ok_or_else(|| io::Error::other("missing starter-kit dependency"))?
            .insert("backend", toml_edit::value("html"));
        fs::write(&manifest, doc.to_string())?;
        expect_diagnostic(&mut check, "sofi::ui! requires a typed Maud schema")?;

        let mut kit = toml_edit::InlineTable::new();
        let kit_dir = workspace.join("tests/fixtures/sync-kit");
        kit.insert(
            "path",
            kit_dir.to_str().ok_or_else(|| io::Error::other("non-UTF-8 checkout path"))?.into(),
        );
        doc["package"]["metadata"]["sofi"]["dependencies"]["@acme/kit"] = toml_edit::value(kit);
        fs::write(&manifest, doc.to_string())?;
        // An HTML library must not count as a second Maud schema.
        let page = "use ui::prelude::*; fn main() { let _: Markup = html! { x-card {} }; }";
        fs::write(&main, format!("sofi::ui!(); {page}"))?;
        run(&mut check)?;

        doc["package"]["metadata"]["sofi"]["dependencies"]["starter-kit"]["backend"] =
            toml_edit::value("maud");
        fs::write(&manifest, doc.to_string())?;
        expect_diagnostic(&mut check, "sofi::ui! found multiple Maud schemas")?;
        fs::write(
            &main,
            format!("mod ui {{ sofi::include_ui!(crate::ui::lib_acme_kit); }} {page}"),
        )?;
        run(&mut check)
    }

    fn expect_diagnostic(command: &mut Command, diagnostic: &str) -> io::Result<()> {
        let output = command.output()?;
        let stderr = String::from_utf8(output.stderr)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mismatch =
            || io::Error::other(format!("expected `{diagnostic}` from {command:?}: {stderr}"));
        (!output.status.success() && stderr.contains(&format!("error: {diagnostic}")))
            .then_some(())
            .ok_or_else(mismatch)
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
        let sofi_path = toml_edit::Value::from(
            sofi.to_str().ok_or_else(|| io::Error::other("non-UTF-8 checkout path"))?,
        );
        let patch = format!("patch.crates-io.sofi.path={sofi_path}");
        let mut nextest = Command::new(env!("CARGO"));
        nextest
            .current_dir(&workspace)
            .args(["bin", "cargo-nextest", "run", "--offline", "--no-tests=fail"])
            .arg("--manifest-path")
            .arg(project.join("Cargo.toml"))
            .arg("--config")
            .arg(&patch)
            .env("CARGO_TARGET_DIR", workspace.join("target/starter-consumer"));

        // The README test must not mask a starter that ships no tests.
        run(&mut nextest)?;
        let tests = project.join("tests/readme");
        fs::create_dir_all(&tests)?;
        fs::write(tests.join("example.rs"), readme_example())?;
        fs::write(tests.join("main.rs"), include_str!("fixtures/readme.rs"))?;
        run(nextest.args(["--test", "readme"]))?;
        check_schema_selection(&project, &workspace, &patch)
    }
}
