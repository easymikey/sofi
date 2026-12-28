#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        process::{Command, Output},
    };

    use crate::support::stderr;

    fn new(parent: &Path, name: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["new", name])
            .current_dir(parent)
            .output()
            .unwrap()
    }

    #[test]
    fn both_starter_dependencies_use_the_linked_sofi_version() {
        let parent = tempfile::tempdir().unwrap();
        let output = new(parent.path(), "demo-app");
        assert!(output.status.success(), "{}", stderr(&output));
        let manifest = fs::read_to_string(parent.path().join("demo-app/Cargo.toml")).unwrap();
        let doc = manifest.parse::<toml_edit::DocumentMut>().unwrap();
        assert_sofi_dependency(&doc["dependencies"]["sofi"]);
        assert_sofi_dependency(&doc["build-dependencies"]["sofi"]);
    }

    fn assert_sofi_dependency(dep: &toml_edit::Item) {
        assert_eq!(dep["version"].as_str(), Some(format!("={}", sofi::VERSION).as_str()));
        assert!(dep.get("registry").is_none());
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
}
