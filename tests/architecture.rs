use std::{fs, path::PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn non_command_imports_command(path: &std::path::Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let prod = text.split("#[cfg(test)]").next().unwrap_or("");
    prod.contains("crate::command").then(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glossary_is_present_and_free_of_implementation_noise() {
        let text = fs::read_to_string(root().join("GLOSSARY.md")).unwrap();
        assert!(
            !text.trim().is_empty() && text.contains("## Language") && text.contains("_Avoid_:")
        );
        let leaks: Vec<_> =
            ["BTreeMap", "BTreeSet", "Vec<", "Arc<", "pub struct", "pub enum", "crate::"]
                .into_iter()
                .filter(|s| text.contains(s))
                .collect();
        assert!(leaks.is_empty(), "GLOSSARY.md leaks Rust tokens: {leaks:?}");
    }

    #[test]
    fn core_dependency_modules_do_not_import_commands() {
        let dir = root().join("crates/sofi-core/src");
        let exempt = [
            "cli.rs",
            "command.rs",
            "command",
            "error.rs",
            "exchange.rs",
            "lib.rs",
            "plan.rs",
            "plan",
        ];
        let violations: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|e| e == "rs"))
            .filter(|path| !path.file_name().is_some_and(|n| exempt.iter().any(|e| n == *e)))
            .filter_map(|path| non_command_imports_command(&path))
            .collect();
        assert!(violations.is_empty(), "core modules import crate::command: {violations:?}");
    }
}
