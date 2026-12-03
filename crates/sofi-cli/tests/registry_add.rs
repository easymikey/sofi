#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        process::{Command, Output},
    };

    use crate::support::stderr;

    fn registry_add(dir: &Path, name: &str, url: &str, flags: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["registry", "add", name, "--url", url])
            .args(flags)
            .current_dir(dir)
            .output()
            .unwrap()
    }

    #[test]
    fn registry_add_creates_the_named_table_and_leaves_npmrc_alone() {
        let project = tempfile::tempdir().unwrap();
        let npmrc = project.path().join(".npmrc");
        std::fs::write(&npmrc, "registry=https://elsewhere.example/\n").unwrap();
        let output = registry_add(
            project.path(),
            "acme",
            "https://npm.acme.dev/",
            &["--scope", "@acme", "--scope", "@icons", "--no-strict-ssl"],
        );
        assert!(output.status.success(), "{}", stderr(&output));
        let cfg = std::fs::read_to_string(project.path().join("sofi.toml")).unwrap();
        assert_eq!(
            cfg,
            "[registries.acme]\nurl = \"https://npm.acme.dev\"\nscopes = [\"@acme\", \"@icons\"]\nstrict-ssl = false\n"
        );
        assert_eq!(
            std::fs::read_to_string(npmrc).unwrap(),
            "registry=https://elsewhere.example/\n"
        );
    }

    #[rstest::rstest]
    #[case::detected("[package.metadata.sofi]\n", &[])]
    #[case::explicit("", &["--config", "Cargo.toml"])]
    fn registry_add_writes_cargo_metadata(#[case] metadata: &str, #[case] flags: &[&str]) {
        let project = tempfile::tempdir().unwrap();
        let cargo = project.path().join("Cargo.toml");
        let base = "# keep this\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n";
        std::fs::write(&cargo, format!("{base}{metadata}")).unwrap();
        let args = [&["--scope", "@acme", "--no-strict-ssl"][..], flags].concat();
        let output = registry_add(project.path(), "acme", "https://npm.acme.dev/", &args);
        assert!(output.status.success(), "{}", stderr(&output));
        let updated = registry_add(
            project.path(),
            "acme",
            "https://new.acme.dev/",
            &["--scope", "@new-acme"],
        );
        assert!(updated.status.success(), "{}", stderr(&updated));
        let cfg = std::fs::read_to_string(cargo).unwrap();
        assert!(cfg.starts_with(base), "{cfg}");
        assert!(cfg.contains("[package.metadata.sofi.registries.acme]\nurl = \"https://new.acme.dev\"\nscopes = [\"@new-acme\"]\n"), "{cfg}");
        assert!(!cfg.contains("strict-ssl"), "{cfg}");
        assert!(!project.path().join("sofi.toml").exists());
    }

    #[test]
    fn registry_add_refuses_a_conflicting_scope_without_writing() {
        let project = tempfile::tempdir().unwrap();
        let cfg = project.path().join("sofi.toml");
        let old = "# keep this\n[registries.first]\nurl = \"https://first.example/\"\nscopes = [\"@acme\"]\n";
        std::fs::write(&cfg, old).unwrap();
        let output = registry_add(
            project.path(),
            "second",
            "https://second.example/",
            &["--scope", "@acme"],
        );
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        let error = stderr(&output);
        assert!(error.contains("conflicting registry URLs for @acme"), "{error}");
        assert_eq!(std::fs::read_to_string(cfg).unwrap(), old);
    }
}
