#[cfg(test)]
mod tests {
    use crate::support::stderr;
    use std::{
        fs,
        path::Path,
        process::{Command, Output},
    };

    fn new(parent: &Path, name: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["new", name])
            .current_dir(parent)
            .output()
            .unwrap()
    }

    #[test]
    fn refuses_existing_destinations_and_paths() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path();
        let result = new(root, "demo-app");
        assert!(result.status.success(), "{}", stderr(&result));
        let source = root.join("demo-app/src/main.rs");
        fs::write(&source, "my changes").unwrap();
        fs::write(root.join("taken"), "keep").unwrap();
        let codes = ["demo-app", "taken", "demo-app/nested", "../escaped"]
            .map(|name| new(root, name).status.code());
        assert_eq!(codes, [Some(2); 4]);
        assert_eq!(fs::read_to_string(source).unwrap(), "my changes");
        assert_eq!(fs::read_to_string(root.join("taken")).unwrap(), "keep");
        assert!(!root.join("demo-app/nested").exists());
    }

    #[test]
    #[ignore = "run by just test-consumer after fetching locked dependencies"]
    fn generated_consumer_serves_page_fragment_and_assets() {
        let parent = tempfile::tempdir().unwrap();
        let result = new(parent.path(), "starter-demo");
        assert!(result.status.success(), "{}", stderr(&result));
        let checkout =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../sofi").canonicalize().unwrap();
        let override_source = format!("patch.crates-io.sofi.path={:?}", checkout.to_str().unwrap());
        let project = parent.path().join("starter-demo");
        // Compile the README's typed snippet against the kit it actually demonstrates.
        let readme = include_str!("../../../README.md");
        let mut blocks = readme.split("```rust\n").skip(1);
        let (example, _) = blocks.next().unwrap().split_once("```").unwrap();
        assert!(blocks.next().is_none(), "expected one Rust example");
        fs::create_dir(project.join("tests")).unwrap();
        fs::write(project.join("tests/readme.rs"), example).unwrap();
        let workspace = checkout.join("../..");
        fs::copy(workspace.join("Cargo.lock"), project.join("Cargo.lock")).unwrap();
        let test = "tests::serves_page_fragment_and_embedded_scripts";
        let run = Command::new(env!("CARGO"))
            .args(["--config", &override_source, "test", "--offline", "--", "--exact", test])
            .current_dir(project)
            .env("CARGO_TARGET_DIR", workspace.join("target/starter-consumer"))
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        let stdout = String::from_utf8(run.stdout).unwrap();
        assert!(stdout.contains("1 passed"), "{stdout}");
    }
}
