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
}
